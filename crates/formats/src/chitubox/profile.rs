//! CHITUBOX print profiles (`.cfgx`): the JSON CHITUBOX keeps per machine
//! under `chitubox2_0/Conf/MachineConfig/<vendor>/`, and reads with Settings
//! → Import Profile. A project holds no print settings, so they travel here.
//!
//! `printerinfo` describes the machine; `material` lists material profiles,
//! `current_material` picks one, and each has `slice` profiles (its
//! `current_slice` picks one) of `print`, `resin`, `advanced`, and `gcode`
//! settings. A setting is an object whose `currentvalue` is the value.
//!
//! Only CHITUBOX knows every key its version wants, so a profile is always
//! made from one of its own: the installed profile for the machine, or one
//! the user exported.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use slicecraft_application::ports::{MadeProfile, ProfileWritten, ResinProfiles};
use slicecraft_domain::resin::ResinSettings;

use crate::mesh_file::{create_parent, temp_beside};

/// The folder of CHITUBOX's data: `$SLICECRAFT_CHITUBOX_CONFIG`, else
/// `$XDG_DATA_HOME/chitubox2_0`, else `~/.local/share/chitubox2_0`.
pub fn data_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SLICECRAFT_CHITUBOX_CONFIG").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let share = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(share.join("chitubox2_0"))
}

/// The machine a profile is for, as CHITUBOX names it.
pub fn machine_of(profile: &Value) -> Option<&str> {
    profile
        .pointer("/printerinfo/machinetype/currentvalue")
        .or_else(|| profile.pointer("/printerinfo/machinename/currentvalue"))
        .and_then(Value::as_str)
}

/// The profiles `Conf/MachineConfig/addMachineList.cfgx` lists (the
/// machines added in CHITUBOX), in its order. It is YAML: each entry has a
/// `dir:` and a `config_path:`.
fn listed(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("addMachineList.cfgx")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut dir = String::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches("- ");
        if let Some(d) = line.strip_prefix("dir:") {
            dir = d.trim().trim_matches('"').to_string();
        } else if let Some(c) = line.strip_prefix("config_path:") {
            out.push(root.join(&dir).join(c.trim().trim_matches('"')));
        }
    }
    out
}

/// The installed profile for `machine_name` in `folder` (CHITUBOX's data
/// folder): of `Conf/MachineConfig/*/*.cfgx` whose machine is that name, in
/// any case, the first that `addMachineList.cfgx` lists, else the first by
/// path.
pub fn find(folder: &Path, machine_name: &str) -> Option<PathBuf> {
    let root = folder.join("Conf").join("MachineConfig");
    let mut found: Vec<PathBuf> = Vec::new();
    for vendor in std::fs::read_dir(&root).ok()?.flatten() {
        let Ok(files) = std::fs::read_dir(vendor.path()) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "cfgx") {
                found.push(p);
            }
        }
    }
    found.sort();
    let listed = listed(&root);
    found.sort_by_key(|p| listed.iter().position(|l| l == p).unwrap_or(usize::MAX));
    found.into_iter().find(|p| {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| {
                machine_of(&v).is_some_and(|m| m.trim().eq_ignore_ascii_case(machine_name.trim()))
            })
    })
}

/// Set `group.key`'s `currentvalue`, when the template has it.
fn set(group: &mut Value, key: &str, value: Value, missing: &mut Vec<String>) {
    match group.get_mut(key).and_then(|s| s.get_mut("currentvalue")) {
        Some(v) => *v = value,
        None => missing.push(key.to_string()),
    }
}

/// The index of `text` in a combobox setting's `valuelist`.
fn index_of(group: &Value, key: &str, text: &str) -> Option<usize> {
    group
        .get(key)?
        .get("valuelist")?
        .as_array()?
        .iter()
        .position(|v| v.as_str() == Some(text))
}

/// The index of `text` in a combobox setting's `showlist` (its labels).
fn label_index(group: &Value, key: &str, text: &str) -> Option<usize> {
    group
        .get(key)?
        .get("showlist")?
        .as_array()?
        .iter()
        .position(|v| v.as_str().is_some_and(|l| l.eq_ignore_ascii_case(text)))
}

/// The anti-aliasing levels a template offers, from its `valuelist`.
fn levels(advanced: &Value) -> Vec<u32> {
    advanced
        .pointer("/antialiaslevel/valuelist")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|v| v.as_str().and_then(|s| s.parse().ok()))
                .collect()
        })
        .unwrap_or_default()
}

const NO_SETTINGS: &str = "no print settings";

/// Put `s` into one slice profile. Returns notes on what could not be set
/// as it is.
pub fn apply(slice: &mut Value, s: &ResinSettings) -> Vec<String> {
    let mut notes = Vec::new();
    let mut missing = Vec::new();
    if let Some(p) = slice.get_mut("print") {
        let f = |v: f64| json!(v);
        for (key, value) in [
            ("layerheight", f(s.layer_height)),
            ("bottomlayercount", json!(s.bottom_layers)),
            ("transitionlayercount", json!(s.transition_layers)),
            ("normalexposuretime", f(s.exposure)),
            ("bottomlayerexposuretime", f(s.bottom_exposure)),
            ("lightofftime", f(s.light_off_delay)),
            ("bottomlightofftime", f(s.bottom_light_off_delay)),
            ("normalresttimeafterretract", f(s.wait_before_cure)),
            ("bottomresttimeafterretract", f(s.bottom_wait_before_cure)),
            ("normalresttimebeforelift", f(s.wait_after_cure)),
            ("bottomresttimebeforelift", f(s.bottom_wait_after_cure)),
            ("normalresttimeafterlift", f(s.wait_after_lift)),
            ("bottomresttimeafterlift", f(s.bottom_wait_after_lift)),
            ("normallayerliftheight", f(s.lift_height)),
            ("normallayerliftspeed", f(s.lift_speed)),
            ("normallayerliftheight2", f(s.lift_height2)),
            ("normallayerliftspeed2", f(s.lift_speed2)),
            ("bottomlayerliftheight", f(s.bottom_lift_height)),
            ("bottomlayerliftspeed", f(s.bottom_lift_speed)),
            ("bottomlayerliftheight2", f(s.bottom_lift_height2)),
            ("bottomlayerliftspeed2", f(s.bottom_lift_speed2)),
            ("normallayerdropspeed", f(s.retract_speed)),
            ("normallayerdropheight2", f(s.retract_height2)),
            ("normallayerdropspeed2", f(s.retract_speed2)),
            ("bottomlayerdropspeed", f(s.bottom_retract_speed)),
            ("bottomlayerdropheight2", f(s.bottom_retract_height2)),
            ("bottomlayerdropspeed2", f(s.bottom_retract_speed2)),
        ] {
            set(p, key, value, &mut missing);
        }
        // Which of the two the printer waits by: rest times, unless only
        // light-off delays are set.
        let delays = s.light_off_delay > 0.0 || s.bottom_light_off_delay > 0.0;
        let rests = [
            s.wait_before_cure,
            s.bottom_wait_before_cure,
            s.wait_after_cure,
            s.bottom_wait_after_cure,
            s.wait_after_lift,
            s.bottom_wait_after_lift,
        ]
        .iter()
        .any(|w| *w > 0.0);
        let mode = if delays && !rests {
            "Light off delay"
        } else {
            "Resting time"
        };
        match label_index(p, "printwaitmode", mode) {
            Some(i) => set(p, "printwaitmode", json!(i), &mut missing),
            None if p.get("printwaitmode").is_some() => notes.push(format!(
                "the template's waiting modes have no '{mode}': left as it was"
            )),
            None => {}
        }
    } else {
        missing.push("print".into());
    }
    if let Some(a) = slice.get_mut("advanced") {
        set(
            a,
            "normallightintensitypwm",
            json!(s.light_pwm),
            &mut missing,
        );
        set(
            a,
            "bottomlightintensitypwm",
            json!(s.bottom_light_pwm),
            &mut missing,
        );
        let on = s.anti_aliasing > 1;
        set(a, "bantialiasing", json!(on), &mut missing);
        if on {
            let offered = levels(a);
            let level = offered
                .iter()
                .copied()
                .filter(|l| *l <= s.anti_aliasing)
                .max()
                .or_else(|| offered.iter().copied().min());
            match level {
                Some(l) => {
                    let i = index_of(a, "antialiaslevel", &l.to_string()).unwrap_or(0);
                    set(a, "antialiaslevel", json!(i), &mut missing);
                    if l != s.anti_aliasing {
                        notes.push(format!(
                            "anti-aliasing {}: CHITUBOX offers {offered:?} for this machine, {l} written",
                            s.anti_aliasing
                        ));
                    }
                }
                None => missing.push("antialiaslevel".into()),
            }
            if let Some(i) = index_of(a, "edgeblurtype", "Anti-aliasing Level") {
                set(a, "edgeblurtype", json!(i), &mut missing);
            }
        }
    } else {
        missing.push("advanced".into());
    }
    let groups = ["print", "advanced", "resin"];
    if groups.iter().all(|g| slice.get(*g).is_none()) {
        return vec![NO_SETTINGS.to_string()];
    }
    if let Some(r) = slice.get_mut("resin") {
        set(r, "resindensity", json!(s.resin_density), &mut missing);
        set(r, "resincost", json!(s.resin_price_per_litre), &mut missing);
    } else {
        missing.push("resin".into());
    }
    if !missing.is_empty() {
        notes.push(format!(
            "the template has no {}: left out",
            missing.join(", ")
        ));
    }
    notes
}

/// `template` (a profile's JSON) with `s` in a material profile named
/// `name`, made from the template's current one and made current itself.
/// Returns the profile, whether a material of that name was replaced, and
/// notes.
pub fn with_settings(
    template: &Value,
    s: &ResinSettings,
    name: &str,
) -> Result<(Value, bool, Vec<String>)> {
    let mut out = template.clone();
    let current = template
        .get("current_material")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let Some(materials) = out.get_mut("material").and_then(Value::as_array_mut) else {
        bail!("not a CHITUBOX machine profile: it has no material list");
    };
    if materials.is_empty() {
        bail!("the CHITUBOX profile has no material profile to start from");
    }
    let mut material = materials[current.min(materials.len() - 1)].clone();
    let slice_index = material
        .get("current_slice")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let Some(slices) = material.get_mut("slice").and_then(Value::as_array_mut) else {
        bail!("the CHITUBOX profile's material has no slice settings");
    };
    if slices.is_empty() {
        bail!("the CHITUBOX profile's material has no slice settings");
    }
    let mut slice = slices[slice_index.min(slices.len() - 1)].clone();
    let notes = apply(&mut slice, s);
    if notes.iter().any(|n| n == NO_SETTINGS) {
        bail!("the CHITUBOX profile's material has no print, advanced, or resin settings");
    }
    *slices = vec![slice];
    material["name"] = json!(name);
    material["current_slice"] = json!(0);
    let existing = materials
        .iter()
        .position(|m| m.get("name").and_then(Value::as_str) == Some(name));
    let index = match existing {
        Some(i) => {
            materials[i] = material;
            i
        }
        None => {
            materials.push(material);
            materials.len() - 1
        }
    };
    out["current_material"] = json!(index);
    Ok((out, existing.is_some(), notes))
}

/// `template` with `s` as material `name`, ready to write: checked and
/// made before anything is written.
pub fn make(template: &Path, s: &ResinSettings, name: &str) -> Result<MadeProfile> {
    let text = std::fs::read(template)
        .with_context(|| format!("cannot read the CHITUBOX profile {}", template.display()))?;
    let value: Value = serde_json::from_slice(&text)
        .with_context(|| format!("{} is not a CHITUBOX profile (JSON)", template.display()))?;
    let machine = machine_of(&value)
        .with_context(|| {
            format!(
                "{} names no machine (printerinfo.machinetype)",
                template.display()
            )
        })?
        .to_string();
    let (out, replaced, notes) =
        with_settings(&value, s, name).with_context(|| format!("in {}", template.display()))?;
    Ok(MadeProfile {
        bytes: serde_json::to_vec_pretty(&out)?,
        report: ProfileWritten {
            path: String::new(),
            template: template.display().to_string(),
            machine,
            material: name.to_string(),
            replaced,
            notes,
        },
    })
}

/// Write a made profile to `path`, beside it first and renamed into place.
pub fn save(profile: &MadeProfile, path: &Path) -> Result<()> {
    create_parent(path)?;
    let temp = temp_beside(path);
    let result = (|| {
        std::fs::write(&temp, &profile.bytes)
            .with_context(|| format!("cannot write {}", path.display()))?;
        std::fs::rename(&temp, path).with_context(|| format!("cannot write {}", path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// CHITUBOX profiles on disk.
pub struct ChituboxProfiles;

impl ResinProfiles for ChituboxProfiles {
    fn installed(&self, machine_name: &str) -> Option<PathBuf> {
        find(&data_folder()?, machine_name)
    }

    fn make(&self, template: &Path, settings: &ResinSettings, name: &str) -> Result<MadeProfile> {
        make(template, settings, name)
    }

    fn write(&self, profile: &MadeProfile, path: &Path) -> Result<()> {
        save(profile, path)
    }
}
