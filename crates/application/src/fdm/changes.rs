//! What a project changes about the presets it names, and the two lists that
//! say so in its settings.
//!
//! The slicer's window trusts a project's values only for the settings named
//! in `different_settings_to_system`; every other setting it takes from the
//! preset, without a word, whatever the project holds. The slicer's command
//! line does not write the list, so [`record`] works it out: the project's
//! settings against the ones the slicer makes from the presets that came
//! with it.

use std::collections::BTreeSet;

use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value};

use super::settings::{is_per_filament, slot_count, strings, text, Config};
use crate::ports::{FdmSlicer, PresetKind};
use crate::task::Task;

/// The changed settings: process, one entry per filament, printer.
const CHANGED: &str = "different_settings_to_system";
/// The preset each user preset was made from, in the same order; empty for
/// a preset that came with the slicer.
const PARENTS: &str = "inherits_group";

/// Which of a project's presets a setting belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The process (print) preset.
    Process,
    /// A slot's filament preset.
    Filament,
    /// The printer preset.
    Printer,
}

/// A setting whose value in the project is not its preset's.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Change {
    /// The slicer's key.
    pub key: String,
    /// The preset that holds the setting.
    pub of: Owner,
    /// The filament's slot, 1-based, for a filament setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<u32>,
    /// The value in the project.
    pub value: String,
    /// The value in the preset that came with the slicer.
    pub preset: String,
}

/// Keys that say what the project is made of, or that the slicer works out
/// for the plate: never a change to a preset.
const NOT_SETTINGS: &[&str] = &[
    "version",
    "name",
    "from",
    "inherits",
    "printer_settings_id",
    "print_settings_id",
    "filament_settings_id",
    CHANGED,
    PARENTS,
    "print_compatible_printers",
    "compatible_printers",
    "compatible_printers_condition",
    "compatible_prints",
    "compatible_prints_condition",
    "compatible_machine_expression_group",
    "compatible_process_expression_group",
    "curr_bed_type",
    "default_filament_colour",
    "filament_colour",
    "filament_colour_type",
    "filament_multi_colour",
    "filament_ids",
    "filament_self_index",
    "filament_map",
    "filament_map_mode",
    "filament_nozzle_map",
    "filament_volume_map",
    "filament_extruder_variant",
    "flush_multiplier",
    "flush_volumes_matrix",
    "flush_volumes_vector",
    "nozzle_volume_type",
    "extruder_ams_count",
    "extruder_colour",
    "extruder_nozzle_stats",
    "print_extruder_id",
    "print_extruder_variant",
    "printer_extruder_id",
    "printer_extruder_variant",
    "wipe_tower_rotation_angle",
    "wipe_tower_x",
    "wipe_tower_y",
];

/// Printer settings by name, for keys the presets at hand do not hold.
/// Checked against the presets of all 65 makers ElegooSlicer 1.5 ships.
const PRINTER_KEYS: &[&str] = &[
    "adaptive_bed_mesh_margin",
    "auto_toolchange_command",
    "auxiliary_fan",
    "bbl_calib_mark_logo",
    "bbl_use_printhost",
    "bed_custom_model",
    "bed_custom_texture",
    "bed_exclude_area",
    "bed_mesh_max",
    "bed_mesh_min",
    "bed_mesh_probe_distance",
    "bed_model",
    "bed_temperature_formula",
    "bed_texture",
    "bed_texture_area",
    "before_layer_change_gcode",
    "best_object_pos",
    "change_extrusion_role_gcode",
    "change_filament_gcode",
    "cooling_tube_length",
    "cooling_tube_retraction",
    "default_bed_type",
    "default_filament_profile",
    "default_print_profile",
    "disable_m73",
    "emit_machine_limits_to_gcode",
    "enable_filament_ramming",
    "enable_long_retraction_when_cut",
    "enable_power_loss_recovery",
    "extra_loading_move",
    "fan_kickstart",
    "fan_speedup_overhangs",
    "fan_speedup_time",
    "file_start_gcode",
    "gcode_flavor",
    "grab_length",
    "head_wrap_detect_zone",
    "high_current_on_filament_swap",
    "host_type",
    "layer_change_gcode",
    "long_retractions_when_cut",
    "manual_filament_change",
    "master_extruder_id",
    "max_layer_height",
    "max_resonance_avoidance_speed",
    "min_layer_height",
    "min_resonance_avoidance_speed",
    "nozzle_diameter",
    "nozzle_flush_dataset",
    "nozzle_height",
    "nozzle_hrc",
    "nozzle_type",
    "nozzle_volume",
    "parking_pos_retraction",
    "parallel_printheads_bed_exclude_areas",
    "parallel_printheads_count",
    "part_cooling_fan_min_pwm",
    "pellet_modded_printer",
    "physical_extruder_map",
    "preferred_orientation",
    "print_host",
    "printing_by_object_gcode",
    "purge_in_prime_tower",
    "resonance_avoidance",
    "scan_first_layer",
    "silent_mode",
    "single_extruder_multi_material",
    "support_air_filtration",
    "support_chamber_temp_control",
    "support_mms",
    "support_multi_bed_types",
    "support_object_skip_flush",
    "support_parallel_printheads",
    "support_wan_network",
    "template_custom_gcode",
    "time_cost",
    "time_lapse_gcode",
    "tool_change_on_wipe_tower",
    "travel_slope",
    "upward_compatible_machine",
    "use_firmware_retraction",
    "use_relative_e_distances",
    "wipe",
    "wipe_tower_type",
    "wrapping_detection_gcode",
    "wrapping_detection_layers",
    "wrapping_exclude_area",
    "z_offset",
];
const PRINTER_PREFIXES: &[&str] = &[
    "machine_",
    "printer_",
    "printable_",
    "printhost_",
    "extruder_",
    "input_shaping_",
    "retract",
    "deretract",
    "thumbnails",
    "wipe_distance",
    "z_hop",
];

/// The owner of `key` by its name alone.
pub(super) fn owner_by_name(key: &str) -> Owner {
    if is_per_filament(key) {
        Owner::Filament
    } else if PRINTER_KEYS.contains(&key) || PRINTER_PREFIXES.iter().any(|p| key.starts_with(p)) {
        Owner::Printer
    } else {
        Owner::Process
    }
}

/// What a project's settings would be if it changed nothing: the slicer's
/// own config of the system presets behind the ones the project names.
pub struct Baseline {
    config: Config,
    process: BTreeSet<String>,
    printer: BTreeSet<String>,
    filament: BTreeSet<String>,
    /// As [`PARENTS`] holds them.
    parents: Vec<String>,
    /// Slots whose filament preset is installed; the others have no baseline.
    known: Vec<bool>,
}

/// One entry of [`CHANGED`] or [`PARENTS`], when the list fits the slots.
fn entry(config: &Config, key: &str, i: usize) -> String {
    let list = strings(config, key);
    if list.len() == slot_count(config).max(1) + 2 {
        list[i].clone()
    } else {
        String::new()
    }
}

impl Baseline {
    /// The baseline of `config`, or `None` when the slicer does not have
    /// its printer or its process (another slicer's project, say).
    pub fn of(slicer: &dyn FdmSlicer, config: &Config, task: &Task) -> Result<Option<Self>> {
        let slots = slot_count(config).max(1);
        // The system preset behind the `i`th entry, and what `PARENTS` says.
        let find = |kind, name: &str, i: usize| -> Result<Option<(Config, String)>> {
            let parent = entry(config, PARENTS, i);
            let system = slicer
                .system_preset(kind, name)
                .or_else(|| slicer.system_preset(kind, &parent));
            let Some(system) = system else {
                return Ok(None);
            };
            let preset = slicer.preset(kind, &system)?;
            Ok(preset.map(|p| {
                let parent = if system == name {
                    String::new()
                } else {
                    system
                };
                (p, parent)
            }))
        };
        let name = |key: &str| config.get(key).map(text).unwrap_or_default();
        let Some((printer, printer_parent)) =
            find(PresetKind::Machine, &name("printer_settings_id"), slots + 1)?
        else {
            return Ok(None);
        };
        let Some((process, process_parent)) =
            find(PresetKind::Process, &name("print_settings_id"), 0)?
        else {
            return Ok(None);
        };
        let names = strings(config, "filament_settings_id");
        let mut filaments = Vec::with_capacity(slots);
        for i in 0..slots {
            let name = names.get(i).map_or("", String::as_str);
            filaments.push(find(PresetKind::Filament, name, i + 1)?);
        }
        // A slot with an unknown preset still needs one in the slicer's run.
        let stand_in = match filaments.iter().flatten().next() {
            Some((p, _)) => p.clone(),
            None => {
                let usual = printer.get("default_filament_profile").map(text);
                let usual = usual.as_deref().unwrap_or_default();
                match slicer.preset(PresetKind::Filament, usual)? {
                    Some(p) => p,
                    None => return Ok(None),
                }
            }
        };
        let mut parents = vec![process_parent];
        parents.extend(filaments.iter().enumerate().map(|(i, f)| match f {
            Some((_, parent)) => parent.clone(),
            None => entry(config, PARENTS, i + 1),
        }));
        parents.push(printer_parent);
        let known = filaments.iter().map(Option::is_some).collect();
        let filaments: Vec<Config> = filaments
            .into_iter()
            .map(|f| f.map_or_else(|| stand_in.clone(), |(p, _)| p))
            .collect();
        let keys = |c: &Config| c.keys().cloned().collect();
        Ok(Some(Self {
            config: slicer.project_settings(&printer, &process, &filaments, task)?,
            process: keys(&process),
            printer: keys(&printer),
            filament: filaments.iter().flat_map(|f| f.keys().cloned()).collect(),
            parents,
            known,
        }))
    }

    fn owner(&self, key: &str) -> Owner {
        if self.process.contains(key) {
            Owner::Process
        } else if self.printer.contains(key) {
            Owner::Printer
        } else if self.filament.contains(key) {
            Owner::Filament
        } else {
            owner_by_name(key)
        }
    }

    /// Whether `config` was saved by the release whose presets these are.
    fn same_release(&self, config: &Config) -> bool {
        config.get("version") == self.config.get("version")
    }

    /// Every setting of `config` that is not as in its presets, by owner,
    /// slot, and key. Settings this slicer does not know are left out. In a
    /// project from another release of the slicer the presets themselves may
    /// have changed since, so there only what the project lists counts.
    pub fn changes(&self, config: &Config) -> Vec<Change> {
        let mut changes = self.differences(config);
        if !self.same_release(config) {
            changes.retain(|c| self.lists(config, c));
        }
        changes
    }

    /// Whether `config` lists `change` in [`CHANGED`].
    fn lists(&self, config: &Config, change: &Change) -> bool {
        entry(config, CHANGED, place(change, self.known.len()))
            .split(';')
            .any(|k| k == change.key)
    }

    fn differences(&self, config: &Config) -> Vec<Change> {
        let mut out = Vec::new();
        for (key, value) in config {
            if NOT_SETTINGS.contains(&key.as_str()) {
                continue;
            }
            let Some(preset) = self.config.get(key) else {
                continue;
            };
            let of = self.owner(key);
            let mut add = |slot: Option<u32>, value: &Value, preset: &Value| {
                if !same(value, preset) {
                    out.push(Change {
                        key: key.clone(),
                        of,
                        slot,
                        value: text(value),
                        preset: text(preset),
                    });
                }
            };
            match (of, value, preset) {
                (Owner::Filament, Value::Array(values), Value::Array(presets))
                    if !presets.is_empty() =>
                {
                    for (i, v) in values.iter().enumerate() {
                        if self.known.get(i).copied().unwrap_or(false) {
                            let preset = presets.get(i).unwrap_or(&presets[0]);
                            add(Some(i as u32 + 1), v, preset);
                        }
                    }
                }
                _ => add(None, value, preset),
            }
        }
        out.sort_by(|a, b| (a.of, a.slot, &a.key).cmp(&(b.of, b.slot, &b.key)));
        out
    }

    /// Write both lists into `config`.
    pub fn record(&self, config: &mut Config) {
        let slots = self.known.len();
        let mut changed: Vec<String> = (0..slots + 2)
            .map(|i| {
                let listed = entry(config, CHANGED, i);
                let slot = i.checked_sub(1).and_then(|slot| self.known.get(slot));
                if slot == Some(&false) {
                    // No baseline to compare the slot with: what it said stays.
                    return listed;
                }
                // So does what this slicer's command line does not write, such
                // as the address of the printer.
                let mut kept = String::new();
                for key in listed.split(';').filter(|k| !k.is_empty()) {
                    if !self.config.contains_key(key) {
                        push_key(&mut kept, key);
                    }
                }
                kept
            })
            .collect();
        for change in self.changes(config) {
            push_key(&mut changed[place(&change, slots)], &change.key);
        }
        config.insert(CHANGED.into(), json!(changed));
        config.insert(PARENTS.into(), json!(self.parents));
    }

    /// The changes `config` does not list, which the slicer's window undoes.
    pub fn unlisted(&self, config: &Config) -> Vec<Change> {
        let mut changes = self.changes(config);
        changes.retain(|c| !self.lists(config, c));
        changes
    }
}

/// Where in [`CHANGED`] a change is listed.
fn place(change: &Change, slots: usize) -> usize {
    match (change.of, change.slot) {
        (Owner::Process, _) => 0,
        (Owner::Filament, slot) => slot.unwrap_or(1) as usize,
        (Owner::Printer, _) => slots + 1,
    }
}

fn push_key(list: &mut String, key: &str) {
    if list.split(';').any(|k| k == key) {
        return;
    }
    if !list.is_empty() {
        list.push(';');
    }
    list.push_str(key);
}

/// Add `keys` to the changed settings by their names, for a project whose
/// presets are not installed and cannot be compared.
pub fn mark<'a>(config: &mut Config, keys: impl IntoIterator<Item = &'a str>) {
    let slots = slot_count(config).max(1);
    let mut changed: Vec<String> = (0..slots + 2).map(|i| entry(config, CHANGED, i)).collect();
    for key in keys {
        if NOT_SETTINGS.contains(&key) {
            continue;
        }
        match owner_by_name(key) {
            Owner::Process => push_key(&mut changed[0], key),
            Owner::Printer => push_key(&mut changed[slots + 1], key),
            Owner::Filament => changed[1..=slots]
                .iter_mut()
                .for_each(|list| push_key(list, key)),
        }
    }
    config.insert(CHANGED.into(), json!(changed));
}

/// Whether two values mean the same: `0.2` and `0.20`, `["0.4"]` and `0.4`,
/// one value and the same value for every extruder.
fn same(a: &Value, b: &Value) -> bool {
    fn parts(v: &Value) -> Vec<&Value> {
        match v {
            Value::Array(a) => a.iter().collect(),
            other => vec![other],
        }
    }
    let one = |a: &Value, b: &Value| {
        let (a, b) = (text(a), text(b));
        let (a, b) = (a.trim(), b.trim());
        let number = |t: &str| {
            let (digits, percent) = match t.strip_suffix('%') {
                Some(d) => (d, true),
                None => (t, false),
            };
            digits.trim().parse::<f64>().ok().map(|n| (n, percent))
        };
        a == b
            || match (number(a), number(b)) {
                (Some((x, p)), Some((y, q))) => p == q && (x - y).abs() < 1e-6,
                _ => false,
            }
    };
    let (a, b) = (parts(a), parts(b));
    match (a.as_slice(), b.as_slice()) {
        ([], []) => true,
        ([], _) | (_, []) => false,
        (a, b) if a.len() == b.len() => a.iter().zip(b).all(|(x, y)| one(x, y)),
        (a, b) if a.len() == 1 || b.len() == 1 => a.iter().all(|x| b.iter().all(|y| one(x, y))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::presets::{tests as fake, StockChoice};
    use super::super::settings;
    use super::*;
    use slicecraft_domain::fdm::{Color, Filament};

    fn stock(slicer: &dyn FdmSlicer, process: Option<&str>, materials: &[&str]) -> Config {
        let filaments = materials
            .iter()
            .enumerate()
            .map(|(i, m)| Filament {
                slot: i as u32 + 1,
                material: m.to_string(),
                color: Color([0, 0, 0]),
                preset: None,
            })
            .collect();
        super::super::presets::stock_config(
            slicer,
            &fake::machine(),
            &StockChoice {
                nozzle: None,
                process,
                bed_type: None,
                filaments,
                filaments_given: false,
            },
            &Task::FREE,
        )
        .unwrap()
        .config
    }

    fn baseline(slicer: &dyn FdmSlicer, config: &Config) -> Baseline {
        Baseline::of(slicer, config, &Task::FREE).unwrap().unwrap()
    }

    #[test]
    fn a_changed_setting_is_listed_where_the_window_looks_for_it() {
        let slicer = fake::cc2();
        let mut c = stock(&slicer, None, &["PLA", "PETG"]);
        let base = baseline(&slicer, &c);
        base.record(&mut c);
        // Nothing changed: colours, plate, and purge volumes are no changes.
        assert_eq!(c[CHANGED], json!(["", "", "", ""]));
        assert_eq!(c[PARENTS], json!(["", "", "", ""]));

        settings::set(&mut c, "spiral_mode", "1");
        settings::set(&mut c, "wall_loops", "1");
        settings::set(&mut c, "layer_height", "0.20");
        settings::set(&mut c, "nozzle_temperature", "210,250");
        settings::set(&mut c, "nozzle_volume", "120");
        assert_eq!(base.unlisted(&c).len(), 4);
        base.record(&mut c);
        assert_eq!(
            c[CHANGED],
            json!([
                "spiral_mode;wall_loops",
                "",
                "nozzle_temperature",
                "nozzle_volume"
            ])
        );
        assert!(base.unlisted(&c).is_empty());
        let changes = base.changes(&c);
        assert_eq!(changes[0].key, "spiral_mode");
        assert_eq!(
            (changes[0].value.as_str(), changes[0].preset.as_str()),
            ("1", "0")
        );
        assert_eq!(changes[2].slot, Some(2));
    }

    #[test]
    fn a_users_preset_is_compared_with_the_one_it_was_made_from() {
        let slicer = fake::cc2();
        let mut c = stock(&slicer, Some("Mine"), &["PLA"]);
        baseline(&slicer, &c).record(&mut c);
        assert_eq!(c[CHANGED], json!(["wall_loops", "", ""]));
        assert_eq!(
            c[PARENTS],
            json!(["0.20mm Standard @Elegoo CC2 0.4 nozzle", "", ""])
        );
        // Without the preset itself, the project still says what it is from.
        c.insert("print_settings_id".into(), json!("Theirs"));
        assert_eq!(baseline(&slicer, &c).parents[0], c[PARENTS][0]);
        c.insert(PARENTS.into(), json!(["", "", ""]));
        assert!(Baseline::of(&slicer, &c, &Task::FREE).unwrap().is_none());
    }

    #[test]
    fn another_releases_presets_are_not_the_users_changes() {
        let slicer = fake::cc2();
        let mut c = stock(&slicer, None, &["PLA"]);
        // The presets of that release had another wall count.
        c.insert("version".into(), json!("1.3.2.9"));
        settings::set(&mut c, "wall_loops", "4");
        settings::set(&mut c, "spiral_mode", "1");
        c.insert(CHANGED.into(), json!(["spiral_mode", "", "print_host"]));
        let base = baseline(&slicer, &c);
        let keys: Vec<String> = base.changes(&c).into_iter().map(|c| c.key).collect();
        assert_eq!(keys, ["spiral_mode"]);
        assert!(base.unlisted(&c).is_empty());
        // A setting changed now is listed, and the address stays.
        mark(&mut c, ["wall_loops"]);
        base.record(&mut c);
        assert_eq!(
            c[CHANGED],
            json!(["spiral_mode;wall_loops", "", "print_host"])
        );
    }

    #[test]
    fn a_slot_whose_preset_is_unknown_keeps_what_it_listed() {
        let slicer = fake::cc2();
        let mut c = stock(&slicer, None, &["PLA", "PLA"]);
        c.insert(
            "filament_settings_id".into(),
            json!(["Elegoo PLA @ECC2", "Czarny"]),
        );
        c.insert(CHANGED.into(), json!(["", "", "filament_flow_ratio", ""]));
        settings::set(&mut c, "nozzle_temperature", "205");
        settings::set(&mut c, "spiral_mode", "1");
        let base = baseline(&slicer, &c);
        base.record(&mut c);
        assert_eq!(
            c[CHANGED],
            json!([
                "spiral_mode",
                "nozzle_temperature",
                "filament_flow_ratio",
                ""
            ])
        );
    }

    #[test]
    fn keys_are_marked_by_name_when_no_preset_can_be_compared() {
        let mut c: Config = serde_json::from_value(json!({
            "filament_settings_id": ["a", "b"], "wall_loops": "3"
        }))
        .unwrap();
        mark(
            &mut c,
            [
                "wall_loops",
                "nozzle_temperature",
                "machine_max_speed_x",
                "wipe_tower_x",
            ],
        );
        mark(&mut c, ["wall_loops", "spiral_mode"]);
        assert_eq!(
            c[CHANGED],
            json!([
                "wall_loops;spiral_mode",
                "nozzle_temperature",
                "nozzle_temperature",
                "machine_max_speed_x"
            ])
        );
    }

    #[test]
    fn values_are_compared_as_numbers_and_per_extruder() {
        for (a, b, equal) in [
            (json!("0.2"), json!("0.20"), true),
            (json!("15%"), json!("15"), false),
            (json!(["0.4"]), json!("0.4"), true),
            (json!(["5", "5"]), json!(["5"]), true),
            (json!(["5", "6"]), json!(["5"]), false),
            (json!("nil"), json!("0"), false),
            (json!([]), json!("0"), false),
            (json!(["0x0", "1x1"]), json!(["0x0", "1x1"]), true),
        ] {
            assert_eq!(same(&a, &b), equal, "{a} {b}");
        }
    }
}
