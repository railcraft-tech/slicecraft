//! `slicecraft.yaml`: the project file. Project printers, defaults for
//! printers, settings, and filaments, named scripts, and model libraries.
//! Every key is optional.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};
use slicecraft_domain::fdm::Filament;
use slicecraft_domain::printer::{Catalog, Printer, PrinterKind, ResinFormat, Source};
use slicecraft_domain::resin::ResinSettings;

use crate::fdm::settings::BED_TYPES;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The built-in printers and the ones under `printers`, checked.
    #[serde(skip)]
    pub printers: Catalog,
    /// `printers` as written: entries by id in file order, resolved by
    /// [`parse_config`]. A YAML mapping, which refuses a repeated id.
    #[serde(default, rename = "printers")]
    printer_entries: serde_yaml_ng::Mapping,
    #[serde(default)]
    pub resin: ResinConfig,
    #[serde(default)]
    pub fdm: FdmConfig,
    /// Scripts `script run --name` runs.
    #[serde(default)]
    pub scripts: BTreeMap<String, NamedScript>,
    #[serde(default)]
    pub library: LibraryConfig,
}

/// Online model libraries. Credentials and provider addresses never go
/// here: a project file from someone else could send them elsewhere. They
/// are in the environment or the user's secrets file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    /// Where downloads go, relative to the project directory; defaults to
    /// `library::DEFAULT_OUTPUT`.
    pub output: Option<String>,
    /// How long `library_files` may answer from cached replies, hours;
    /// defaults to `library::DEFAULT_CACHE_HOURS`, 0 turns the cache off.
    pub cache_hours: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResinConfig {
    /// Printer id; defaults to the Saturn 4 Ultra 16K.
    pub printer: Option<String>,
    /// `goo`, the only format; defaults to the printer's first format.
    pub format: Option<String>,
    /// Setting overrides by name, as `resin_settings` lists them.
    #[serde(default)]
    pub settings: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FdmConfig {
    /// Printer id; defaults to the Centauri Carbon 2.
    pub printer: Option<String>,
    /// What is loaded in each slot: slots 1, 2, 3, ... in any order, none
    /// left out.
    #[serde(default)]
    pub filaments: Vec<Filament>,
    /// The build plate stock settings are for, as the slicer names it
    /// (`Textured PEI Plate`); defaults to the printer's own.
    pub bed_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedScript {
    /// Relative to the project directory.
    pub file: String,
    #[serde(default)]
    pub description: String,
}

pub fn parse_config(text: &str) -> Result<Config, String> {
    if text.trim().is_empty() {
        return Ok(Config::default());
    }
    let mut config: Config =
        serde_yaml_ng::from_str(text).map_err(|err| format!("slicecraft.yaml: {err}"))?;
    let mut catalog = Catalog::built_in();
    for (key, entry) in std::mem::take(&mut config.printer_entries) {
        let id = match key {
            serde_yaml_ng::Value::String(id) => id,
            other => serde_yaml_ng::to_string(&other)
                .map_err(|e| e.to_string())?
                .trim()
                .to_string(),
        };
        let printer = serde_json::to_value(&entry)
            .map_err(|e| e.to_string())
            .and_then(|entry| project_printer(&catalog, &id, entry))
            .map_err(|e| format!("slicecraft.yaml printers.{id}: {e}"))?;
        catalog
            .add(printer)
            .map_err(|e| format!("slicecraft.yaml printers.{id}: {e}"))?;
    }
    config.printers = catalog;
    check_resin(&config)?;
    check_fdm(&mut config)?;
    if let Some(output) = &config.library.output {
        let path = std::path::Path::new(output);
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!(
                "slicecraft.yaml library.output: '{output}' must be a directory inside the project"
            ));
        }
    }
    if let Some(hours) = config.library.cache_hours {
        if !(0.0..=24.0 * 365.0).contains(&hours) {
            return Err(format!(
                "slicecraft.yaml library.cache_hours: {hours} is not 0 to 8760"
            ));
        }
    }
    Ok(config)
}

/// What `resin` names exists: the printer, the format, and every setting.
fn check_resin(config: &Config) -> Result<(), String> {
    if let Some(id) = &config.resin.printer {
        let p = config
            .printers
            .find(id)
            .map_err(|e| format!("slicecraft.yaml resin.printer: {e}"))?;
        if p.resin().is_none() {
            return Err(format!(
                "slicecraft.yaml resin.printer: {id} is not a resin printer"
            ));
        }
    }
    if let Some(format) = &config.resin.format {
        if ResinFormat::of_extension(format).is_none() {
            return Err(format!(
                "slicecraft.yaml resin.format: '{format}' is not a format slicecraft writes; use goo"
            ));
        }
    }
    let mut known = ResinSettings::default();
    for (key, value) in &config.resin.settings {
        known
            .set(key, value)
            .map_err(|e| format!("slicecraft.yaml resin.settings: {e}"))?;
    }
    Ok(())
}

/// What `fdm` names exists; its filaments are put in slot order.
fn check_fdm(config: &mut Config) -> Result<(), String> {
    if let Some(id) = &config.fdm.printer {
        let p = config
            .printers
            .find(id)
            .map_err(|e| format!("slicecraft.yaml fdm.printer: {e}"))?;
        if p.fdm().is_none() {
            return Err(format!(
                "slicecraft.yaml fdm.printer: {id} is not an FDM printer"
            ));
        }
    }
    if let Some(bed) = &config.fdm.bed_type {
        if !BED_TYPES.contains(&bed.as_str()) {
            return Err(format!(
                "slicecraft.yaml fdm.bed_type: '{bed}' is not a plate the slicer knows. Use {}",
                BED_TYPES.join(", ")
            ));
        }
    }
    let filaments = &mut config.fdm.filaments;
    filaments.sort_by_key(|f| f.slot);
    for (i, f) in filaments.iter().enumerate() {
        let wanted = i as u32 + 1;
        if f.slot != wanted {
            let what = format!("{} {}", f.material, f.color.hex());
            return Err(match filaments[..i].last() {
                Some(before) if before.slot == f.slot => format!(
                    "slicecraft.yaml fdm.filaments: slot {} is given twice ({} {}, {what})",
                    f.slot,
                    before.material,
                    before.color.hex()
                ),
                _ => format!(
                    "slicecraft.yaml fdm.filaments: slot {wanted} is missing, but slot {} ({what}) is given: number the slots 1, 2, 3, ...",
                    f.slot
                ),
            });
        }
    }
    Ok(())
}

/// Keys of a printer entry that are not machine data.
const PRINTER_KEYS: [&str; 2] = ["vendor", "model"];
/// Keys the file may not set: the id is the entry's key, the source is
/// known, resin defaults are given as `settings`, and an FDM printer's
/// starting presets are its default nozzle's.
const RESERVED_KEYS: [&str; 6] = [
    "id",
    "source",
    "kind",
    "defaults",
    "slicer_printer",
    "slicer_process",
];

/// One entry under `printers`: flat fields as `printers_show` lists them,
/// over a built-in printer when it names a `base`.
fn project_printer(catalog: &Catalog, id: &str, entry: Value) -> Result<Printer, String> {
    let Value::Object(mut entry) = entry else {
        return Err("expected a map of printer fields".into());
    };
    if let Some(key) = RESERVED_KEYS.iter().find(|k| entry.contains_key(**k)) {
        return Err(match *key {
            "defaults" => "give resin settings as `settings`, not `defaults`".into(),
            "id" => "the id is the entry's key; leave `id` out".into(),
            "slicer_printer" | "slicer_process" => {
                format!("leave `{key}` out: it is the nozzle_diameter nozzle's preset in `nozzles`")
            }
            _ => format!("unknown field `{key}`"),
        });
    }
    let settings = match entry.remove("settings") {
        None => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => return Err("settings: expected a map of setting names to values".into()),
    };
    let mut base_resin = None;
    let mut fields = match entry.remove("base") {
        None => Map::new(),
        Some(Value::String(base)) => {
            let base = catalog
                .all()
                .iter()
                .filter(|p| p.source == Source::BuiltIn)
                .find(|p| p.id.eq_ignore_ascii_case(&base))
                .ok_or_else(|| {
                    format!(
                        "base '{base}' is not a built-in printer. Built in: {}",
                        built_in_ids(catalog)
                    )
                })?;
            base_resin = base.resin();
            let wanted = entry.get("type").and_then(Value::as_str);
            let has = type_name(&base.kind);
            if wanted.is_some_and(|t| t != has) {
                return Err(format!(
                    "type {} differs from the base {}, which is {has}",
                    wanted.unwrap_or_default(),
                    base.id
                ));
            }
            flat(base)?
        }
        Some(_) => return Err("base: expected a built-in printer id".into()),
    };
    merge(&mut fields, entry);
    let mut printer = unflat(id, fields)?;
    if let PrinterKind::Fdm(m) = &mut printer.kind {
        if let Ok(n) = m.nozzle(None) {
            (m.slicer_printer, m.slicer_process) =
                (n.printer_preset.clone(), n.process_preset.clone());
        }
    }
    match (&mut printer.kind, settings) {
        (PrinterKind::Resin(m), settings) => {
            // The base's defaults, unless they were forced for a tilt vat
            // this printer does not have.
            m.defaults = match base_resin {
                Some(b) if !b.tilt_vat || m.tilt_vat => b.defaults.clone(),
                _ => ResinSettings::default(),
            };
            for (key, value) in settings.iter().flatten() {
                m.defaults
                    .set(key, value)
                    .map_err(|e| format!("settings: {e}"))?;
            }
            if m.tilt_vat {
                m.defaults = m.defaults.clone().for_tilt_vat();
            }
        }
        (PrinterKind::Fdm(_), Some(_)) => {
            return Err("settings are resin settings; an FDM printer takes its settings from slicer presets".into());
        }
        (PrinterKind::Fdm(_), None) => {}
    }
    Ok(printer)
}

fn type_name(kind: &PrinterKind) -> &'static str {
    match kind {
        PrinterKind::Resin(_) => "resin",
        PrinterKind::Fdm(_) => "fdm",
    }
}

fn built_in_ids(catalog: &Catalog) -> String {
    catalog
        .all()
        .iter()
        .filter(|p| p.source == Source::BuiltIn)
        .map(|p| p.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A built-in printer as a project entry would write it: flat, without id
/// and source.
fn flat(printer: &Printer) -> Result<Map<String, Value>, String> {
    let Value::Object(mut map) = serde_json::to_value(printer).map_err(|e| e.to_string())? else {
        unreachable!("a printer is an object");
    };
    map.remove("id");
    map.remove("source");
    if let Some(Value::Object(kind)) = map.get_mut("kind") {
        for derived in ["defaults", "slicer_printer", "slicer_process"] {
            kind.remove(derived);
        }
    }
    if let Some(Value::Object(kind)) = map.remove("kind") {
        map.extend(kind);
    }
    Ok(map)
}

/// `vendor` and `model` stay; every other field is machine data under `kind`.
fn unflat(id: &str, fields: Map<String, Value>) -> Result<Printer, String> {
    let mut top = Map::new();
    let mut kind = Map::new();
    for (key, value) in fields {
        if PRINTER_KEYS.contains(&key.as_str()) {
            top.insert(key, value);
        } else {
            kind.insert(key, value);
        }
    }
    if !kind.contains_key("type") {
        return Err("type is missing: resin or fdm (or name a built-in `base`)".into());
    }
    top.insert("id".into(), Value::String(id.into()));
    top.insert("kind".into(), Value::Object(kind));
    serde_json::from_value(Value::Object(top)).map_err(|e| e.to_string())
}

/// `over` onto `base`: maps merge key by key, anything else replaces.
fn merge(base: &mut Map<String, Value>, over: Map<String, Value>) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(Value::Object(b)), Value::Object(o)) => merge(b, o),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_config_parses_and_typos_are_refused() {
        let text = r##"
resin:
  printer: saturn4-ultra-16k
  format: goo
  settings: { exposure: 2.5, bottom_layers: 6 }
fdm:
  filaments:
    - { slot: 1, material: PLA, color: "#FFFFFF" }
    - { slot: 2, material: PLA, color: black }
scripts:
  plate: { file: scripts/plate.rhai, description: Arrange the plate }
"##;
        let c = parse_config(text).unwrap();
        assert_eq!(c.resin.settings["exposure"], 2.5);
        assert_eq!(c.fdm.filaments[1].color.hex(), "#000000");
        assert_eq!(c.scripts["plate"].file, "scripts/plate.rhai");
        assert!(parse_config("resn: {}").is_err());
        let library = parse_config("library: { output: dl, cache_hours: 2 }")
            .unwrap()
            .library;
        assert_eq!(library.output.as_deref(), Some("dl"));
        assert_eq!(library.cache_hours, Some(2.0));
        let e = parse_config("library: { cache_hours: -1 }").unwrap_err();
        assert!(e.contains("cache_hours"), "{e}");
        for outside in ["/tmp/x", "../x", "a/../../x"] {
            let e = parse_config(&format!("library: {{ output: \"{outside}\" }}")).unwrap_err();
            assert!(e.contains("inside the project"), "{e}");
        }
        // Addresses and credentials are the user's, not the project's.
        let e = parse_config("library: { providers: { thingiverse: { url: x } } }").unwrap_err();
        assert!(e.contains("unknown field `providers`"), "{e}");
        assert!(parse_config("").unwrap().scripts.is_empty());
    }

    #[test]
    fn filament_slots_are_read_and_checked() {
        let slots = |text: &str| parse_config(&format!("fdm:\n  filaments:\n{text}"));
        let c = slots(
            "    - { slot: 2, material: PETG, color: \"#FF0000\" }\n    - { slot: 1, material: PLA, color: \"#00FF00\" }\n",
        )
        .unwrap();
        let in_order: Vec<_> = c
            .fdm
            .filaments
            .iter()
            .map(|f| (f.slot, f.material.as_str()))
            .collect();
        assert_eq!(in_order, [(1, "PLA"), (2, "PETG")]);
        let e = slots("    - { slot: 3, material: PLA, color: red }\n").unwrap_err();
        assert!(e.contains("slot 1 is missing"), "{e}");
        let e = slots(
            "    - { slot: 1, material: PLA, color: red }\n    - { slot: 1, material: PETG, color: blue }\n",
        )
        .unwrap_err();
        assert!(e.contains("slot 1 is given twice"), "{e}");
        let e = slots("    - { slot: 1, material: PLA, color: red, presset: x }\n").unwrap_err();
        assert!(e.contains("presset"), "{e}");
    }

    #[test]
    fn names_that_exist_nowhere_are_refused_where_they_stand() {
        for (text, part) in [
            ("resin: { printer: saturn5 }", "resin.printer"),
            (
                "resin: { printer: centauri-carbon-2 }",
                "not a resin printer",
            ),
            ("resin: { format: ctb }", "resin.format"),
            ("resin: { settings: { exposur: 2 } }", "exposur"),
            ("fdm: { printer: nope }", "fdm.printer"),
            ("fdm: { printer: saturn4-ultra-16k }", "not an FDM printer"),
            ("fdm: { bed_type: Glass }", "Textured PEI Plate"),
        ] {
            let e = parse_config(text).unwrap_err();
            assert!(e.starts_with("slicecraft.yaml ") && e.contains(part), "{e}");
        }
        let c = parse_config("fdm: { bed_type: Textured PEI Plate }").unwrap();
        assert_eq!(c.fdm.bed_type.as_deref(), Some("Textured PEI Plate"));
    }

    fn printer(text: &str, id: &str) -> Printer {
        parse_config(text)
            .unwrap()
            .printers
            .find(id)
            .unwrap()
            .clone()
    }

    fn refused(text: &str) -> String {
        parse_config(text).unwrap_err()
    }

    #[test]
    fn a_resin_printer_is_defined_from_scratch() {
        let p = printer(
            r#"
printers:
  mars5-ultra:
    type: resin
    vendor: Elegoo
    model: Mars 5 Ultra
    plate: { width_px: 9024, height_px: 5120, pixel_mm: [0.018, 0.018], height_mm: 165 }
    machine_name: ELEGOO Mars 5 Ultra
    formats: [goo]
    mirrored: true
    tilt_vat: true
    tilt_seconds: 3
    settings: { exposure: 2.2, lift_height: 6 }
resin:
  printer: mars5-ultra
"#,
            "mars5-ultra",
        );
        let m = p.resin().unwrap();
        assert_eq!(p.source, Source::Project);
        assert_eq!(m.plate.width_px, 9024);
        assert_eq!(m.defaults.exposure, 2.2);
        // A tilt vat forces the lift after the settings, as built-in ones do.
        assert_eq!(m.defaults.lift_height, 0.05);
        assert!((p.volume()[0] - 162.432).abs() < 1e-9);
    }

    #[test]
    fn a_base_printer_changes_only_what_the_entry_names() {
        let text = r#"
printers:
  my-saturn:
    base: saturn4-ultra-16k
    model: Saturn 4 Ultra 16K (our unit)
    plate: { height_mm: 200 }
    tilt_seconds: 4.5
    settings: { exposure: 2.6 }
  cc2-single:
    base: Centauri-Carbon-2
    filament_slots: 1
    keepouts: []
"#;
        let saturn = printer(text, "my-saturn");
        let m = saturn.resin().unwrap();
        assert_eq!((m.plate.width_px, m.plate.height_mm), (15120, 200.0));
        assert_eq!((m.tilt_seconds, m.defaults.exposure), (4.5, 2.6));
        assert_eq!(saturn.vendor, "Elegoo");
        let cc2 = printer(text, "cc2-single");
        let f = cc2.fdm().unwrap();
        assert_eq!((f.filament_slots, f.nozzles.len()), (1, 4));
        assert!(f.keepouts.is_empty());
    }

    #[test]
    fn a_base_without_its_tilt_vat_gets_lifting_motion_back() {
        let p = printer(
            "printers: { lift: { base: saturn4-ultra-16k, tilt_vat: false, settings: { exposure: 2.6 } } }",
            "lift",
        );
        let s = &p.resin().unwrap().defaults;
        assert_eq!(s.lift_height, ResinSettings::default().lift_height);
        assert!(s.lift_height > 1.0 && s.exposure == 2.6, "{s:?}");
        let kept = printer("printers: { tilt: { base: saturn4-ultra-16k } }", "tilt");
        assert_eq!(kept.resin().unwrap().defaults.lift_height, 0.05);
    }

    #[test]
    fn project_printers_keep_the_file_order() {
        let c = parse_config(
            "printers:\n  zz: { base: saturn4-ultra-16k }\n  aa: { base: saturn4-ultra-16k }\n",
        )
        .unwrap();
        let ids: Vec<_> = c.printers.all().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids[2..], ["zz", "aa"]);
    }

    #[test]
    fn a_full_fdm_printer_parses() {
        let p = printer(
            r#"
printers:
  generic-fdm:
    type: fdm
    vendor: Generic
    model: 220 mm bed
    volume: [220, 220, 250]
    nozzle_diameter: 0.4
    nozzles:
      - { diameter: 0.4, printer_preset: "My Printer 0.4 nozzle", process_preset: "0.20mm Standard @My Printer" }
    filament_slots: 1
    slicer_model: My Printer
    slicer_filament: Generic PLA @My Printer
    thumbnails: [[300, 300], [96, 96]]
    keepouts: [{ name: the clips, area: [0, 0, 220, 5] }]
"#,
            "generic-fdm",
        );
        let f = p.fdm().unwrap();
        assert_eq!(f.thumbnail(), (300, 300));
        assert_eq!(f.slicer_printer, "My Printer 0.4 nozzle");
        assert_eq!(f.keepouts[0].area, [0.0, 0.0, 220.0, 5.0]);
    }

    #[test]
    fn broken_printers_are_refused_with_their_id() {
        let e = refused("printers: { saturn4-ultra-16k: { base: saturn4-ultra-16k } }");
        assert!(
            e.contains("printers.saturn4-ultra-16k") && e.contains("built-in"),
            "{e}"
        );
        let e = refused("printers: { x: { base: saturn4-ultra-16k, tilt_secs: 2 } }");
        assert!(e.contains("tilt_secs"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, plate: { widht_px: 2 } } }");
        assert!(e.contains("widht_px"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, type: fdm } }");
        assert!(e.contains("differs"), "{e}");
        let e = refused("printers: { x: { base: nope } }");
        assert!(e.contains("not a built-in"), "{e}");
        let e = refused("printers: { x: { type: resin, vendor: A, model: B } }");
        assert!(e.contains("missing field"), "{e}");
        let e = refused("printers: { x: { vendor: A, model: B } }");
        assert!(e.contains("type is missing"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, defaults: {} } }");
        assert!(e.contains("settings"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, settings: { exposre: 2 } } }");
        assert!(e.contains("unknown setting"), "{e}");
        let e = refused("printers: { x: { base: centauri-carbon-2, settings: { exposure: 2 } } }");
        assert!(e.contains("resin settings"), "{e}");
        let e = refused("printers: { x: { base: centauri-carbon-2, nozzle_diameter: 0.5 } }");
        assert!(e.contains("nozzle_diameter"), "{e}");
        let cc2 = printer(
            "printers: { x: { base: centauri-carbon-2, nozzle_diameter: 0.6 } }",
            "x",
        );
        assert_eq!(
            cc2.fdm().unwrap().slicer_process,
            "0.30mm Standard @Elegoo CC2 0.6 nozzle"
        );
        let e = refused("printers: { x: { base: centauri-carbon-2, slicer_printer: P } }");
        assert!(e.contains("nozzle_diameter nozzle"), "{e}");
        let e = refused("printers: { x: { base: centauri-carbon-2, thumbnails: [[313, 173]] } }");
        assert!(e.contains("square"), "{e}");
        let e = refused("printers: { X Y: { base: centauri-carbon-2 } }");
        assert!(e.contains("lowercase"), "{e}");
        let e =
            refused("printers: { x: { base: saturn4-ultra-16k, plate: { pixel_mm: [0, 0.02] } } }");
        assert!(e.contains("pixel_mm[0]"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, machine_name: A machine name longer than 31 bytes } }");
        assert!(e.contains("31 bytes"), "{e}");
        let e = refused("printers: { x: { base: saturn4-ultra-16k, settings: { exposure: -1 } } }");
        assert!(e.contains("exposure"), "{e}");
        let e = refused("printers: { x: { base: centauri-carbon-2, volume: [1e300, 5, 5] } }");
        assert!(e.contains("volume x"), "{e}");
        let e = refused("printers: { x: { base: centauri-carbon-2, keepouts: [{ name: k, area: [300, 0, 310, 5] }] } }");
        assert!(e.contains("off the"), "{e}");
        let e = refused("printers: { a: { base: saturn4-ultra-16k }, b: { base: a } }");
        assert!(
            e.ends_with("Built in: saturn4-ultra-16k, centauri-carbon-2"),
            "{e}"
        );
        let e = refused(
            "printers:\n  dup: { base: saturn4-ultra-16k }\n  dup: { base: centauri-carbon-2 }\n",
        );
        assert!(e.contains("duplicate entry") && e.contains("dup"), "{e}");
    }
}
