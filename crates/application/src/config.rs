//! `slicecraft.yaml`: project defaults for printers, settings, filaments,
//! and named scripts. Every key is optional.

use std::collections::BTreeMap;

use serde::Deserialize;
use slicecraft_domain::fdm::Filament;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub resin: ResinConfig,
    #[serde(default)]
    pub fdm: FdmConfig,
    /// Scripts `script run --name` runs.
    #[serde(default)]
    pub scripts: BTreeMap<String, NamedScript>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResinConfig {
    /// Printer id; defaults to the Saturn 4 Ultra 16K.
    pub printer: Option<String>,
    /// `goo` or `ctb`; defaults to the printer's first format.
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
    /// What is loaded in each slot.
    #[serde(default)]
    pub filaments: Vec<Filament>,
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
    serde_yaml::from_str(text).map_err(|err| format!("slicecraft.yaml: {err}"))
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
        assert!(parse_config("").unwrap().scripts.is_empty());
    }
}
