//! `Metadata/project_settings.config`: the one flat JSON object OrcaSlicer,
//! BambuStudio, and ElegooSlicer keep a project's printer, process, and
//! filament settings in. Every per-filament key holds one entry per slot.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use slicecraft_domain::fdm::flush::flush_volume;
use slicecraft_domain::fdm::{Color, Filament};

use super::changes::{owner_by_name, Owner};

/// A project config, or a flattened preset.
pub type Config = Map<String, Value>;

/// Per-filament settings that are not named `filament_*`.
const PER_FILAMENT: &[&str] = &[
    "nozzle_temperature",
    "nozzle_temperature_initial_layer",
    "nozzle_temperature_range_low",
    "nozzle_temperature_range_high",
    "hot_plate_temp",
    "hot_plate_temp_initial_layer",
    "textured_plate_temp",
    "textured_plate_temp_initial_layer",
    "cool_plate_temp",
    "cool_plate_temp_initial_layer",
    "eng_plate_temp",
    "eng_plate_temp_initial_layer",
    "supertack_plate_temp",
    "supertack_plate_temp_initial_layer",
    "textured_cool_plate_temp",
    "textured_cool_plate_temp_initial_layer",
    "chamber_temperatures",
    "fan_max_speed",
    "fan_min_speed",
    "fan_cooling_layer_time",
    "close_fan_the_first_x_layers",
    "full_fan_speed_layer",
    "overhang_fan_speed",
    "overhang_fan_threshold",
    "slow_down_layer_time",
    "slow_down_min_speed",
    "slow_down_for_layer_cooling",
    "temperature_vitrification",
    "required_nozzle_HRC",
    "pressure_advance",
    "enable_pressure_advance",
    "activate_air_filtration",
    "during_print_exhaust_fan_speed",
    "complete_print_exhaust_fan_speed",
    "additional_cooling_fan_speed",
    "default_filament_colour",
    "reduce_fan_stop_start_freq",
    "dont_slow_down_outer_wall",
    "enable_overhang_bridge_fan",
    "support_material_interface_fan_speed",
    "internal_bridge_fan_speed",
    "ironing_fan_speed",
    "idle_temperature",
    "chamber_temperature",
    "activate_air_filtration_during_print",
    "activate_air_filtration_on_completion",
    "activate_chamber_temp_control",
    "adaptive_pressure_advance",
    "adaptive_pressure_advance_bridges",
    "adaptive_pressure_advance_model",
    "adaptive_pressure_advance_overhangs",
    "long_retractions_when_ec",
    "retraction_distances_when_ec",
    "pellet_flow_coefficient",
    "volumetric_speed_coefficients",
];

/// Lists that are not per filament even when their length happens to equal
/// the slot count: points, areas, and lists sized otherwise.
const NOT_PER_FILAMENT: &[&str] = &[
    "printable_area",
    "bed_exclude_area",
    "extruder_printable_area",
    "head_wrap_detect_zone",
    "wrapping_exclude_area",
    "thumbnails",
    "flush_volumes_matrix",
    "flush_volumes_vector",
    "different_settings_to_system",
    "inherits_group",
    "wipe_tower_x",
    "wipe_tower_y",
    "start_end_points",
    "print_extruder_id",
    "print_extruder_variant",
];

/// Keys of a preset file that describe the file, not a setting.
const PRESET_ONLY: &[&str] = &[
    "name",
    "inherits",
    "type",
    "from",
    "instantiation",
    "setting_id",
    "filament_id",
    "compatible_printers",
    "description",
    "renamed_from",
    "alias",
    "version",
    "is_custom_defined",
    "base_id",
    "user_id",
    "updated_time",
];

/// The build plates the slicer knows, as `curr_bed_type` names them, in the
/// order a preset's `default_bed_type` numbers them from 1.
pub const BED_TYPES: [&str; 6] = [
    "Cool Plate",
    "Engineering Plate",
    "High Temp Plate",
    "Textured PEI Plate",
    "Textured Cool Plate",
    "Supertack Plate",
];

/// The plate a flattened printer preset comes with, when it names one.
pub fn default_bed_type(machine: &Config) -> Option<&'static str> {
    let named = text(machine.get("default_bed_type")?);
    match named.trim().parse::<usize>() {
        Ok(n) => BED_TYPES.get(n.checked_sub(1)?).copied(),
        Err(_) => BED_TYPES
            .iter()
            .find(|b| b.eq_ignore_ascii_case(named.trim()))
            .copied(),
    }
}

/// Whether `key` holds one entry per filament slot.
pub fn is_per_filament(key: &str) -> bool {
    (key.starts_with("filament_") && key != "filament_map_mode") || PER_FILAMENT.contains(&key)
}

/// Slots the config describes.
pub fn slot_count(config: &Config) -> usize {
    ["filament_settings_id", "filament_colour"]
        .iter()
        .filter_map(|k| config.get(*k).and_then(Value::as_array))
        .map(Vec::len)
        .max()
        .unwrap_or(0)
}

pub(super) fn strings(config: &Config, key: &str) -> Vec<String> {
    match config.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_string())
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// The filament slots a config describes.
pub fn filaments_of(config: &Config) -> Vec<Filament> {
    let colours = strings(config, "filament_colour");
    let types = strings(config, "filament_type");
    let presets = strings(config, "filament_settings_id");
    (0..slot_count(config))
        .map(|i| Filament {
            slot: i as u32 + 1,
            material: types.get(i).cloned().unwrap_or_else(|| "PLA".into()),
            color: colours
                .get(i)
                .and_then(|c| Color::parse(c).ok())
                .unwrap_or(Color([255, 255, 255])),
            preset: presets.get(i).cloned().filter(|p| !p.is_empty()),
        })
        .collect()
}

/// The first entry of a preset value: filament presets store one-entry lists.
fn first(v: &Value) -> Value {
    match v {
        Value::Array(a) => a.first().cloned().unwrap_or(json!("")),
        other => other.clone(),
    }
}

/// Put `filaments` on `config`'s slots, and say what could not be matched.
///
/// Slot i keeps slot i's per-filament settings and preset. A slot that names
/// a preset `preset` can find gets that preset's settings. A slot past the
/// config's own copies its slot 1. Colours and materials come from
/// `filaments`; a material that differs from the slot's preset is a warning.
///
/// `known` lists more per-filament keys, the keys of a filament preset of
/// the installed slicer. Without one, a list as long as the old slot count,
/// when there were several slots, is taken as per filament too, unless its
/// name says it is the printer's: those have two entries of their own, for
/// the normal and the silent mode.
pub fn set_filaments(
    config: &mut Config,
    filaments: &[Filament],
    preset: &dyn Fn(&str) -> Option<Config>,
    known: &[String],
) -> Vec<String> {
    let mut warnings = Vec::new();
    let n = filaments.len().max(1);
    let old = slot_count(config).max(1);
    let old_types = strings(config, "filament_type");
    let old_presets = strings(config, "filament_settings_id");
    let old_colours = strings(config, "filament_colour");
    let keys: Vec<String> = config
        .iter()
        .filter(|(k, v)| {
            !NOT_PER_FILAMENT.contains(&k.as_str())
                && (is_per_filament(k)
                    || known.contains(k)
                    || (known.is_empty()
                        && old > 1
                        && v.as_array().is_some_and(|a| a.len() == old)
                        && owner_by_name(k) != Owner::Printer))
        })
        .map(|(k, _)| k.clone())
        .collect();
    for key in &keys {
        if let Some(Value::Array(values)) = config.get_mut(key) {
            if let Some(first) = values.first().cloned() {
                values.resize(n, first);
            }
        }
    }
    let mut preset_names = Vec::with_capacity(n);
    let mut types: Vec<String> = filaments.iter().map(|f| f.material.clone()).collect();
    // Slots whose preset changed: their parent and differences are reset.
    let mut replaced = Vec::new();
    for (i, f) in filaments.iter().enumerate() {
        let slot = i + 1;
        let kept = old_presets
            .get(i)
            .or(old_presets.first())
            .cloned()
            .unwrap_or_default();
        match &f.preset {
            Some(name) if Some(name) != old_presets.get(i) => match preset(name) {
                Some(p) => {
                    for (k, v) in &p {
                        if is_per_filament(k) && !PRESET_ONLY.contains(&k.as_str()) {
                            let entry = config
                                .entry(k.clone())
                                .or_insert_with(|| Value::Array(vec![first(v); n]));
                            if let Value::Array(values) = entry {
                                values.resize(n, first(v));
                                values[i] = first(v);
                            }
                        }
                    }
                    if let Some(id) = p.get("filament_id") {
                        set_at(config, "filament_ids", i, n, first(id));
                    }
                    if let Some(t) = p
                        .get("filament_type")
                        .map(first)
                        .and_then(|v| v.as_str().map(str::to_string))
                    {
                        if !t.eq_ignore_ascii_case(&f.material) {
                            warnings.push(format!(
                                "slot {slot}: the preset {name} is for {t}, not {}; the slot is {t}",
                                f.material
                            ));
                        }
                        types[i] = t;
                    }
                    replaced.push(i);
                    preset_names.push(name.clone());
                }
                None => {
                    warnings.push(format!(
                        "slot {slot}: no filament preset '{name}' was found, so only its name is set; its settings are slot {}'s ({kept})",
                        if i < old { slot } else { 1 }
                    ));
                    preset_names.push(name.clone());
                }
            },
            Some(name) => preset_names.push(name.clone()),
            None => {
                if i >= old {
                    warnings.push(format!(
                        "slot {slot}: the settings have {old} slot(s), so slot {slot} copies slot 1's filament settings ({kept})"
                    ));
                }
                if let Some(t) = old_types.get(i).or(old_types.first()) {
                    if !t.eq_ignore_ascii_case(&f.material) {
                        warnings.push(format!(
                            "slot {slot}: material {} but the slot's preset ({kept}) is for {t}; its temperatures stay. Give a preset (MATERIAL:COLOR:PRESET) to change them",
                            f.material
                        ));
                    }
                }
                preset_names.push(kept);
            }
        }
    }
    let list = |values: Vec<String>| Value::Array(values.into_iter().map(Value::String).collect());
    config.insert(
        "filament_colour".into(),
        list(filaments.iter().map(|f| f.color.hex()).collect()),
    );
    config.insert("filament_type".into(), list(types));
    // Lists that name each slot, not settings to copy.
    if config.contains_key("filament_self_index") {
        config.insert(
            "filament_self_index".into(),
            list((1..=n).map(|i| i.to_string()).collect()),
        );
    }
    if config.contains_key("filament_multi_colour") {
        config.insert(
            "filament_multi_colour".into(),
            list(filaments.iter().map(|f| f.color.hex()).collect()),
        );
    }
    config.insert("filament_settings_id".into(), list(preset_names));
    set_flush(config, &old_colours, filaments);
    for key in ["different_settings_to_system", "inherits_group"] {
        if let Some(Value::Array(v)) = config.get_mut(key) {
            if v.len() >= 2 {
                let printer = v.pop().unwrap_or(json!(""));
                let process = v.remove(0);
                let slot1 = v.first().cloned().unwrap_or(json!(""));
                v.resize(n, slot1);
                for &i in &replaced {
                    v[i] = json!("");
                }
                v.insert(0, process);
                v.push(printer);
            }
        }
    }
    warnings
}

fn set_at(config: &mut Config, key: &str, i: usize, n: usize, value: Value) {
    let entry = config
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(vec![value.clone(); n]));
    if let Value::Array(values) = entry {
        let fill = values.first().cloned().unwrap_or_else(|| value.clone());
        values.resize(n, fill);
        values[i] = value;
    }
}

/// The volume a change purged in every matrix slicecraft wrote before it
/// worked volumes out from the colours.
const OLD_FLUSH: &str = "280";

/// Purge volumes for `filaments`, worked out from their colours as the
/// slicer's window does. A volume between two slots whose colours stay as in
/// `old_colours` is kept: the user may have tuned it.
fn set_flush(config: &mut Config, old_colours: &[String], filaments: &[Filament]) {
    let matrix = strings(config, "flush_volumes_matrix");
    let old = old_colours.len();
    let tuned =
        matrix.len() == old * old && matrix.iter().any(|v| v != "0" && v.as_str() != OLD_FLUSH);
    let same = |i: usize| {
        old_colours
            .get(i)
            .and_then(|c| Color::parse(c).ok())
            .is_some_and(|c| c == filaments[i].color)
    };
    let nozzle_volume = strings(config, "nozzle_volume")
        .first()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    let n = filaments.len();
    let mut flush = Vec::with_capacity(n * n);
    for r in 0..n {
        for c in 0..n {
            flush.push(json!(if tuned && same(r) && same(c) {
                matrix[r * old + c].clone()
            } else {
                flush_volume(filaments[r].color, filaments[c].color, nozzle_volume).to_string()
            }));
        }
    }
    config.insert("flush_volumes_matrix".into(), Value::Array(flush));
    config.insert(
        "flush_volumes_vector".into(),
        Value::Array(vec![json!("140"); n * 2]),
    );
}

/// How the slicer makes supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SupportKind {
    Off,
    /// Under every overhang.
    Normal,
    Tree,
    /// Only where support paint or an enforcer part asks for them.
    NormalManual,
    TreeManual,
}

/// Support settings in slicecraft's words.
#[derive(Debug, Clone, Default)]
pub struct SupportChoice {
    pub kind: Option<SupportKind>,
    /// Supports for overhangs flatter than this many degrees.
    pub angle: Option<f64>,
    pub on_plate_only: Option<bool>,
    /// The slot supports print with; 0 is the object's own.
    pub slot: Option<u32>,
    /// The slot of the layers that touch the model.
    pub interface_slot: Option<u32>,
}

impl SupportChoice {
    /// The slicer settings this stands for, on a printer with `slots` slots.
    pub fn settings(&self, slots: u32) -> Result<Vec<(&'static str, String)>> {
        let mut out: Vec<(&'static str, String)> = Vec::new();
        if let Some(kind) = self.kind {
            let made = match kind {
                SupportKind::Off => None,
                SupportKind::Normal => Some("normal(auto)"),
                SupportKind::Tree => Some("tree(auto)"),
                SupportKind::NormalManual => Some("normal(manual)"),
                SupportKind::TreeManual => Some("tree(manual)"),
            };
            out.push(("enable_support", u8::from(made.is_some()).to_string()));
            if let Some(made) = made {
                out.push(("support_type", made.into()));
            }
        }
        if let Some(a) = self.angle {
            if !(0.0..=90.0).contains(&a) {
                bail!("support_angle {a}: give 0 to 90 degrees");
            }
            out.push(("support_threshold_angle", a.round().to_string()));
        }
        if let Some(only) = self.on_plate_only {
            out.push(("support_on_build_plate_only", u8::from(only).to_string()));
        }
        for (key, slot) in [
            ("support_filament", self.slot),
            ("support_interface_filament", self.interface_slot),
        ] {
            if let Some(slot) = slot {
                if slot > slots {
                    bail!("{key}: slot {slot} is outside 0..{slots}");
                }
                out.push((key, slot.to_string()));
            }
        }
        Ok(out)
    }
}

/// `KEY=VALUE`.
pub fn parse_pair(pair: &str) -> Result<(&str, &str)> {
    let (key, value) = pair
        .split_once('=')
        .with_context(|| format!("'{pair}' is not KEY=VALUE"))?;
    Ok((key.trim(), value.trim()))
}

/// Set `key`. A list keeps its form: comma-separated values, or one value
/// for every entry. Returns a warning when the config had no such key.
pub fn set(config: &mut Config, key: &str, value: &str) -> Option<String> {
    let warning = (!config.contains_key(key))
        .then(|| format!("'{key}' was not in the project's settings; check the slicer knows it"));
    // How many values the setting holds, when it is a list.
    let length = match config.get(key) {
        Some(Value::Array(old)) => Some(old.len()),
        None if is_per_filament(key) => Some(slot_count(config)),
        _ => None,
    };
    let new = match length {
        Some(length) => {
            let parts: Vec<Value> = value.split(',').map(|p| json!(p.trim())).collect();
            Value::Array(match parts.as_slice() {
                [one] => vec![one.clone(); length.max(1)],
                _ => parts,
            })
        }
        None => json!(value),
    };
    config.insert(key.to_string(), new);
    warning
}

/// One setting worth showing, with its value as text.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Setting {
    /// The slicer's key.
    pub key: String,
    /// The value; a list per slot is joined with commas.
    pub value: String,
}

/// The settings people check before printing, in this order.
pub const KEY_SETTINGS: &[&str] = &[
    "printer_settings_id",
    "print_settings_id",
    "nozzle_diameter",
    "layer_height",
    "initial_layer_print_height",
    "wall_loops",
    "top_shell_layers",
    "bottom_shell_layers",
    "sparse_infill_density",
    "sparse_infill_pattern",
    "enable_support",
    "support_type",
    "support_on_build_plate_only",
    "support_threshold_angle",
    "enable_prime_tower",
    "prime_tower_width",
    "ironing_type",
    "brim_type",
    "seam_position",
    "curr_bed_type",
    "filament_settings_id",
    "nozzle_temperature",
];

pub fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(", "),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// [`KEY_SETTINGS`] that `config` has.
pub fn key_settings(config: &Config) -> Vec<Setting> {
    KEY_SETTINGS
        .iter()
        .filter_map(|k| {
            config.get(*k).map(|v| Setting {
                key: k.to_string(),
                value: text(v),
            })
        })
        .collect()
}

/// A setting two configs disagree on.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SettingDiff {
    /// The slicer's key.
    pub key: String,
    /// The value in this project; missing means the slicer's default.
    pub this: Option<String>,
    /// The value in the other project.
    pub other: Option<String>,
}

/// Settings that differ, by key. Bookkeeping keys are skipped.
pub fn diff(this: &Config, other: &Config) -> Vec<SettingDiff> {
    let skip = [
        "version",
        "name",
        "from",
        "different_settings_to_system",
        "inherits_group",
    ];
    let mut keys: Vec<&String> = this.keys().chain(other.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| !skip.contains(&k.as_str()))
        .filter(|k| this.get(*k) != other.get(*k))
        .map(|k| SettingDiff {
            key: k.clone(),
            this: this.get(k).map(text),
            other: other.get(k).map(text),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filament(slot: u32, material: &str, color: &str, preset: Option<&str>) -> Filament {
        Filament {
            slot,
            material: material.into(),
            color: Color::parse(color).unwrap(),
            preset: preset.map(str::to_string),
        }
    }

    fn template() -> Config {
        serde_json::from_value(json!({
            "filament_settings_id": ["czarny", "bialy", "zolty", "czerwony"],
            "filament_colour": ["#000000", "#FFFFFF", "#FFFF00", "#FF0000"],
            "filament_type": ["PLA", "PLA", "PLA", "PLA"],
            "nozzle_temperature": ["210", "215", "220", "225"],
            "nozzle_diameter": ["0.4"],
            "flush_volumes_matrix": ["0","1","2","3","4","0","6","7","8","9","0","11","12","13","14","0"],
            "inherits_group": ["process", "f1", "f2", "f3", "f4", "printer"]
        }))
        .unwrap()
    }

    #[test]
    fn a_new_slot_leaves_the_printers_two_entry_lists_alone() {
        let two = [
            filament(1, "PLA", "#000000", None),
            filament(2, "PLA", "#FFFFFF", None),
        ];
        let three = [two.as_slice(), &[filament(3, "PLA", "#FF0000", None)]].concat();
        // With a slicer's list of filament settings, and without.
        for known in [vec!["nozzle_temperature".to_string()], Vec::new()] {
            let mut c = template();
            let _ = set_filaments(&mut c, &two, &|_| None, &known);
            c.insert("machine_max_speed_x".into(), json!(["500", "200"]));
            c.insert("start_end_points".into(), json!(["30x-3", "54x245"]));
            let _ = set_filaments(&mut c, &three, &|_| None, &known);
            assert_eq!(strings(&c, "machine_max_speed_x"), ["500", "200"]);
            assert_eq!(strings(&c, "start_end_points"), ["30x-3", "54x245"]);
            assert_eq!(strings(&c, "nozzle_temperature").len(), 3);
        }
    }

    #[test]
    fn fewer_slots_shrink_every_per_slot_list() {
        let mut c = template();
        c.insert("filament_self_index".into(), json!(["1", "2", "3", "4"]));
        c.insert("unknown_per_slot".into(), json!(["a", "b", "c", "d"]));
        c.insert(
            "printable_area".into(),
            json!(["0x0", "256x0", "256x256", "0x256"]),
        );
        c.insert("from_preset".into(), json!(["x"]));
        let f = vec![
            filament(1, "PLA", "#000000", None),
            filament(2, "PLA", "#FFFFFF", None),
        ];
        let mut without = c.clone();
        let _ = set_filaments(&mut without, &f, &|_| None, &[]);
        assert_eq!(strings(&without, "unknown_per_slot"), vec!["a", "b"]);
        let _ = set_filaments(&mut c, &f, &|_| None, &["from_preset".to_string()]);
        assert_eq!(strings(&c, "filament_self_index"), vec!["1", "2"]);
        assert_eq!(strings(&c, "printable_area").len(), 4);
        assert_eq!(strings(&c, "from_preset"), vec!["x", "x"]);
        assert_eq!(strings(&c, "nozzle_temperature"), vec!["210", "215"]);
    }

    #[test]
    fn colours_change_but_each_slot_keeps_its_own_preset() {
        let mut c = template();
        let f = vec![
            filament(1, "PLA", "#1A1A1A", None),
            filament(2, "PLA", "#F2F2F2", None),
            filament(3, "PLA", "#F2C200", None),
            filament(4, "PLA", "#D02020", None),
        ];
        let warnings = set_filaments(&mut c, &f, &|_| None, &[]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            strings(&c, "filament_settings_id"),
            vec!["czarny", "bialy", "zolty", "czerwony"]
        );
        assert_eq!(
            strings(&c, "nozzle_temperature"),
            vec!["210", "215", "220", "225"]
        );
        assert_eq!(strings(&c, "filament_colour")[3], "#D02020");
        // New colours, new purge volumes: from black to white the most.
        let flush: Vec<u32> = strings(&c, "flush_volumes_matrix")
            .iter()
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(flush[0], 0);
        assert!(flush[1] > 400 && flush[1] > flush[4], "{flush:?}");
        assert_eq!(strings(&c, "nozzle_diameter"), vec!["0.4"]);
    }

    #[test]
    fn extra_slots_copy_slot_one_and_say_so_and_presets_bring_their_settings() {
        let mut c = template();
        let mut f: Vec<Filament> = (1..=5)
            .map(|i| filament(i, "PLA", "#808080", None))
            .collect();
        f[1] = filament(2, "PETG", "#808080", None);
        f[2] = filament(3, "PETG", "#808080", Some("Elegoo PETG @ECC2"));
        let petg: Config = serde_json::from_value(json!({
            "name": "Elegoo PETG @ECC2", "filament_id": "EPETG", "nozzle_temperature": ["240"], "filament_type": ["PETG"]
        }))
        .unwrap();
        // The preset decides the material; a different one in the spec is a warning.
        let mut pla_named_petg = template();
        let one = vec![filament(1, "PLA", "#FFFFFF", Some("Elegoo PETG @ECC2"))];
        let w = set_filaments(&mut pla_named_petg, &one, &|_| Some(petg.clone()), &[]);
        assert_eq!(strings(&pla_named_petg, "filament_type"), vec!["PETG"]);
        assert!(w.iter().any(|x| x.contains("is for PETG")), "{w:?}");
        let warnings = set_filaments(
            &mut c,
            &f,
            &|name| (name == "Elegoo PETG @ECC2").then(|| petg.clone()),
            &[],
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("slot 2: material PETG"));
        assert!(warnings[1].contains("slot 5"));
        assert_eq!(
            strings(&c, "nozzle_temperature"),
            vec!["210", "215", "240", "225", "210"]
        );
        assert_eq!(strings(&c, "filament_settings_id")[2], "Elegoo PETG @ECC2");
        assert_eq!(strings(&c, "filament_ids")[2], "EPETG");
        assert_eq!(strings(&c, "filament_settings_id")[4], "czarny");
        assert_eq!(strings(&c, "flush_volumes_matrix").len(), 25);
        assert_eq!(
            strings(&c, "inherits_group"),
            vec!["process", "f1", "f2", "", "f4", "f1", "printer"]
        );
    }

    #[test]
    fn purge_volumes_stay_only_between_unchanged_colours_someone_tuned() {
        let mut c = template();
        c.insert("nozzle_volume".into(), json!(["107"]));
        let mut f = filaments_of(&c);
        f[3].color = Color([255, 255, 255]);
        let _ = set_filaments(&mut c, &f, &|_| None, &[]);
        let flush = strings(&c, "flush_volumes_matrix");
        assert_eq!(flush[1..3], ["1", "2"], "kept: {flush:?}");
        assert_eq!(flush[3], "667", "black to white, worked out");
        assert_eq!(flush[7], "0", "white to white");
        // The one volume slicecraft used to write is not a choice.
        c.insert(
            "flush_volumes_matrix".into(),
            json!((0..16)
                .map(|i| if i % 5 == 0 { "0" } else { OLD_FLUSH })
                .collect::<Vec<_>>()),
        );
        let _ = set_filaments(&mut c, &f, &|_| None, &[]);
        assert_eq!(strings(&c, "flush_volumes_matrix")[1], "667");
    }

    #[test]
    fn support_words_stand_for_slicer_settings() {
        let choice = SupportChoice {
            kind: Some(SupportKind::TreeManual),
            angle: Some(35.4),
            on_plate_only: Some(true),
            slot: Some(0),
            interface_slot: Some(4),
        };
        assert_eq!(
            choice.settings(4).unwrap(),
            [
                ("enable_support", "1".to_string()),
                ("support_type", "tree(manual)".into()),
                ("support_threshold_angle", "35".into()),
                ("support_on_build_plate_only", "1".into()),
                ("support_filament", "0".into()),
                ("support_interface_filament", "4".into()),
            ]
        );
        assert!(choice.settings(3).unwrap_err().to_string().contains("0..3"));
        let off = SupportChoice {
            kind: Some(SupportKind::Off),
            ..SupportChoice::default()
        };
        assert_eq!(off.settings(4).unwrap(), [("enable_support", "0".into())]);
        let steep = SupportChoice {
            angle: Some(91.0),
            ..SupportChoice::default()
        };
        assert!(steep.settings(4).is_err());
    }

    #[test]
    fn a_setting_keeps_the_form_it_has() {
        let mut c = template();
        assert_eq!(set(&mut c, "nozzle_temperature", "230"), None);
        assert_eq!(strings(&c, "nozzle_temperature"), ["230"; 4]);
        set(&mut c, "nozzle_temperature", "1, 2,3,4");
        assert_eq!(strings(&c, "nozzle_temperature"), ["1", "2", "3", "4"]);
        let w = set(&mut c, "wall_loops", "3").unwrap();
        assert!(w.contains("'wall_loops' was not"), "{w}");
        assert_eq!(c["wall_loops"], "3");
        assert_eq!(parse_pair(" a = b=c ").unwrap(), ("a", "b=c"));
        assert!(parse_pair("a").is_err());
    }

    #[test]
    fn a_printers_default_plate_is_a_number_or_a_name() {
        let with = |v: &str| {
            let mut m = Config::new();
            m.insert("default_bed_type".into(), json!(v));
            default_bed_type(&m)
        };
        assert_eq!(with("4"), Some("Textured PEI Plate"));
        assert_eq!(with("Cool Plate"), Some("Cool Plate"));
        assert_eq!((with("0"), with("9"), with("")), (None, None, None));
        assert_eq!(default_bed_type(&Config::new()), None);
    }

    #[test]
    fn key_settings_and_diffs_read_a_config() {
        let c = template();
        assert_eq!(filaments_of(&c).len(), 4);
        assert_eq!(key_settings(&c)[0].key, "nozzle_diameter");
        let mut other = c.clone();
        other.insert("nozzle_diameter".into(), json!(["0.2"]));
        other.insert("only_there".into(), json!("1"));
        let d = diff(&c, &other);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].other.as_deref(), Some("0.2"));
        assert_eq!(d[1].this, None);
    }
}
