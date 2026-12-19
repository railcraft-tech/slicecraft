//! `Metadata/project_settings.config`: the one flat JSON object OrcaSlicer,
//! BambuStudio, and ElegooSlicer keep a project's printer, process, and
//! filament settings in. Every per-filament key holds one entry per slot.

use serde::Serialize;
use serde_json::{json, Map, Value};
use slicecraft_domain::fdm::{Color, Filament};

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
    "adaptive_pressure_advance",
    "adaptive_pressure_advance_bridges",
    "adaptive_pressure_advance_model",
    "adaptive_pressure_advance_overhangs",
    "long_retractions_when_ec",
    "retraction_distances_when_ec",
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

fn strings(config: &Config, key: &str) -> Vec<String> {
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
/// the installed slicer. A list as long as the old slot count, when there
/// were several slots, is taken as per filament too.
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
    let keys: Vec<String> = config
        .iter()
        .filter(|(k, v)| {
            !NOT_PER_FILAMENT.contains(&k.as_str())
                && (is_per_filament(k)
                    || known.contains(k)
                    || (old > 1 && v.as_array().is_some_and(|a| a.len() == old)))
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
    set_flush(config, old, n);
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

/// Purge volumes for `n` slots: the old matrix where it reaches, 280 mm³
/// elsewhere, 0 on the diagonal.
fn set_flush(config: &mut Config, old: usize, n: usize) {
    let matrix: Vec<String> = strings(config, "flush_volumes_matrix");
    let mut flush = Vec::with_capacity(n * n);
    for r in 0..n {
        for c in 0..n {
            let kept = (r < old && c < old && matrix.len() == old * old)
                .then(|| matrix[r * old + c].clone());
            flush.push(json!(kept.unwrap_or_else(|| if r == c {
                "0".into()
            } else {
                "280".into()
            })));
        }
    }
    config.insert("flush_volumes_matrix".into(), Value::Array(flush));
    config.insert(
        "flush_volumes_vector".into(),
        Value::Array(vec![json!("140"); n * 2]),
    );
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
        let _ = set_filaments(&mut c, &f, &|_| None, &["from_preset".to_string()]);
        assert_eq!(strings(&c, "unknown_per_slot"), vec!["a", "b"]);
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
        assert_eq!(strings(&c, "flush_volumes_matrix")[1], "1");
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
