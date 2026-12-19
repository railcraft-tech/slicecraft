//! An installed ElegooSlicer or OrcaSlicer: the [`FdmSlicer`] port.
//!
//! - The binary comes from `SLICECRAFT_SLICER`, else `elegoo-slicer`,
//!   `orca-slicer`, `ElegooSlicer`, or `OrcaSlicer` on `PATH`.
//! - Presets are searched in the user's presets
//!   (`~/.config/<Slicer>/user/default`), then the user's updated system
//!   profiles (`~/.config/<Slicer>/system`), then the profiles shipped with
//!   the binary (`<install>/resources/profiles`, or
//!   `SLICECRAFT_SLICER_RESOURCES`). A preset is flattened through its
//!   `inherits` chain.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use slicecraft_application::fdm::settings::Config;
use slicecraft_application::ports::{FdmSlicer, PresetKind, SliceRun};

/// An installed slicer.
pub struct OrcaSlicer {
    binary: PathBuf,
    /// `ElegooSlicer` or `OrcaSlicer`: the config directory's name.
    name: String,
    profile_dirs: Vec<PathBuf>,
    user_dir: Option<PathBuf>,
    index: HashMap<(Kind, String), PathBuf>,
    version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Machine,
    Process,
    Filament,
}

impl From<PresetKind> for Kind {
    fn from(k: PresetKind) -> Self {
        match k {
            PresetKind::Machine => Self::Machine,
            PresetKind::Process => Self::Process,
            PresetKind::Filament => Self::Filament,
        }
    }
}

const BINARIES: &[&str] = &["elegoo-slicer", "orca-slicer", "ElegooSlicer", "OrcaSlicer"];

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn read_json(path: &Path) -> Result<Map<String, Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not a JSON object", path.display()))
}

/// The app version from the slicer's `<Name>.conf`, a JSON file whose
/// `app.version` is the version that last ran.
fn conf_version(text: &str) -> Option<String> {
    // The file can carry comment lines before the JSON.
    let start = text.find('{')?;
    let json: Value = serde_json::from_str(&text[start..]).ok()?;
    json["app"]["version"]
        .as_str()
        .or_else(|| json["version"].as_str())
        .map(str::to_string)
}

/// `01.05.03.05` as projects write it: `1.5.3.5`.
fn project_version(bundle: &str) -> String {
    bundle
        .split('.')
        .map(|p| p.trim_start_matches('0'))
        .map(|p| if p.is_empty() { "0" } else { p })
        .collect::<Vec<_>>()
        .join(".")
}

impl OrcaSlicer {
    /// The installed slicer, or `None` when there is none.
    pub fn find() -> Result<Option<Self>> {
        let binary = match std::env::var_os("SLICECRAFT_SLICER") {
            Some(p) => Some(PathBuf::from(p)),
            None => BINARIES.iter().find_map(|b| on_path(b)),
        };
        let Some(binary) = binary else {
            return Ok(None);
        };
        if !binary.is_file() {
            bail!("SLICECRAFT_SLICER={} is not a file", binary.display());
        }
        let real = std::fs::canonicalize(&binary).unwrap_or_else(|_| binary.clone());
        let stem = real
            .file_name()
            .or(binary.file_name())
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let shown = binary.to_string_lossy().to_ascii_lowercase();
        let name = if shown.contains("orca") || stem.contains("orca") {
            "OrcaSlicer"
        } else {
            "ElegooSlicer"
        }
        .to_string();
        let resources = match std::env::var_os("SLICECRAFT_SLICER_RESOURCES") {
            Some(p) => Some(PathBuf::from(p)),
            None => real
                .ancestors()
                .skip(1)
                .take(3)
                .map(|d| d.join("resources"))
                .chain([PathBuf::from(format!(
                    "/usr/share/{}/resources",
                    name.to_ascii_lowercase()
                ))])
                .find(|d| d.join("profiles").is_dir()),
        };
        let config = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join(&name));
        let mut profile_dirs = Vec::new();
        if let Some(c) = &config {
            if c.join("system").is_dir() {
                profile_dirs.push(c.join("system"));
            }
        }
        if let Some(r) = &resources {
            profile_dirs.push(r.join("profiles"));
        }
        let app_version = config
            .as_ref()
            .and_then(|c| std::fs::read_to_string(c.join(format!("{name}.conf"))).ok())
            .and_then(|text| conf_version(&text));
        let user_dir = config
            .map(|c| c.join("user").join("default"))
            .filter(|d| d.is_dir());
        let mut slicer = Self {
            binary,
            name,
            profile_dirs,
            user_dir,
            index: HashMap::new(),
            version: "1.5.3.5".into(),
        };
        slicer.build_index()?;
        if let Some(v) = app_version {
            slicer.version = v;
        }
        Ok(Some(slicer))
    }

    /// Index every preset by kind and name; earlier directories win.
    fn build_index(&mut self) -> Result<()> {
        if let Some(user) = self.user_dir.clone() {
            for (dir, kind) in [
                ("machine", Kind::Machine),
                ("process", Kind::Process),
                ("filament", Kind::Filament),
            ] {
                let Ok(entries) = std::fs::read_dir(user.join(dir)) else {
                    continue;
                };
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("json") {
                        continue;
                    }
                    let name = read_json(&path)
                        .ok()
                        .and_then(|j| j.get("name").and_then(Value::as_str).map(str::to_string))
                        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()));
                    if let Some(name) = name {
                        self.index.entry((kind, name)).or_insert(path);
                    }
                }
            }
        }
        for dir in self.profile_dirs.clone() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut bundles: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                .collect();
            bundles.sort();
            for bundle in bundles {
                let Ok(json) = read_json(&bundle) else {
                    continue;
                };
                let vendor = bundle
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if vendor == "Elegoo" || (vendor == "OrcaSlicer" && self.name == "OrcaSlicer") {
                    if let Some(v) = json.get("version").and_then(Value::as_str) {
                        self.version = project_version(v);
                    }
                }
                for (list, kind) in [
                    ("machine_list", Kind::Machine),
                    ("process_list", Kind::Process),
                    ("filament_list", Kind::Filament),
                ] {
                    for item in json
                        .get(list)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let (Some(name), Some(sub)) =
                            (item["name"].as_str(), item["sub_path"].as_str())
                        else {
                            continue;
                        };
                        self.index
                            .entry((kind, name.to_string()))
                            .or_insert_with(|| dir.join(&vendor).join(sub));
                    }
                }
            }
        }
        Ok(())
    }

    fn flatten(&self, kind: Kind, name: &str, depth: usize) -> Result<Option<Config>> {
        if depth > 16 {
            bail!("preset '{name}' inherits more than 16 levels deep");
        }
        let Some(path) = self.index.get(&(kind, name.to_string())) else {
            return Ok(None);
        };
        let own = read_json(path)?;
        let mut out = match own
            .get("inherits")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
        {
            Some(parent) => self.flatten(kind, parent, depth + 1)?.with_context(|| {
                format!("preset '{name}' inherits '{parent}', which is not installed")
            })?,
            None => Config::new(),
        };
        for (k, v) in own {
            out.insert(k, v);
        }
        Ok(Some(out))
    }
}

impl FdmSlicer for OrcaSlicer {
    fn describe(&self) -> String {
        format!(
            "{} ({}), presets from {}",
            self.name,
            self.binary.display(),
            self.user_dir
                .iter()
                .chain(&self.profile_dirs)
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn version(&self) -> String {
        self.version.clone()
    }

    fn application(&self) -> String {
        format!("{}-{}", self.name, self.version)
    }

    fn preset(&self, kind: PresetKind, name: &str) -> Result<Option<Config>> {
        self.flatten(kind.into(), name, 0)
    }

    fn presets(&self, kind: PresetKind, filter: &str) -> Vec<String> {
        let kind = Kind::from(kind);
        let mut names: Vec<String> = self
            .index
            .keys()
            .filter(|(k, n)| *k == kind && n.contains(filter) && !n.starts_with("fdm_"))
            .map(|(_, n)| n.clone())
            .collect();
        names.sort();
        names
    }

    fn project_settings(
        &self,
        machine: &Config,
        process: &Config,
        filaments: &[Config],
    ) -> Result<Config> {
        let dir = std::env::temp_dir().join(format!(
            "slicecraft-presets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir)?;
        let result = (|| -> Result<Config> {
            let write = |name: &str, preset: &Config| -> Result<PathBuf> {
                let mut p = preset.clone();
                // The command line reads a flattened preset; it must not inherit.
                p.remove("inherits");
                let path = dir.join(name);
                std::fs::write(&path, serde_json::to_vec_pretty(&Value::Object(p))?)?;
                Ok(path)
            };
            let m = write("machine.json", machine)?;
            let p = write("process.json", process)?;
            let mut fs = Vec::new();
            for (i, f) in filaments.iter().enumerate() {
                fs.push(
                    write(&format!("filament_{i}.json"), f)?
                        .display()
                        .to_string(),
                );
            }
            let model = dir.join("cube.stl");
            std::fs::write(&model, cube_stl())?;
            let out = dir.join("settings.3mf");
            let (code, log) = self.run(
                &[
                    "--load-settings".into(),
                    format!("{};{}", m.display(), p.display()),
                    "--load-filaments".into(),
                    fs.join(";"),
                    // The command line puts this under --outputdir.
                    "--export-3mf".into(),
                    "settings.3mf".into(),
                    "--outputdir".into(),
                    dir.display().to_string(),
                    model.display().to_string(),
                ],
                &dir,
                Duration::from_secs(120),
            )?;
            if code != 0 || !out.is_file() {
                bail!(
                    "{} could not make a project from these presets (exit {code}):\n{log}",
                    self.name
                );
            }
            let mut zip = zip::ZipArchive::new(std::fs::File::open(&out)?)?;
            let mut text = String::new();
            std::io::Read::read_to_string(
                &mut zip
                    .by_name("Metadata/project_settings.config")
                    .context("the slicer's project has no settings")?,
                &mut text,
            )?;
            serde_json::from_str(&text).context("the slicer's project settings are not JSON")
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn slice(&self, project: &Path, out_dir: &Path, timeout: Duration) -> Result<SliceRun> {
        std::fs::create_dir_all(out_dir)?;
        let (code, log) = self.run(
            &[
                "--slice".into(),
                "0".into(),
                "--outputdir".into(),
                out_dir.display().to_string(),
                project.display().to_string(),
            ],
            out_dir,
            timeout,
        )?;
        let result = std::fs::read_to_string(out_dir.join("result.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let mut gcode: Vec<PathBuf> = std::fs::read_dir(out_dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("gcode"))
            .collect();
        gcode.sort();
        Ok(SliceRun {
            code,
            result,
            gcode,
            log,
        })
    }
}

impl OrcaSlicer {
    /// Run the slicer with `args`, its output in `dir/slicer.log`, and stop
    /// it after `timeout`. The exit code and the log's last lines.
    fn run(&self, args: &[String], dir: &Path, timeout: Duration) -> Result<(i32, String)> {
        let log_path = dir.join("slicer.log");
        let log = std::fs::File::create(&log_path)?;
        let mut child = Command::new(&self.binary)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .with_context(|| format!("cannot start {}", self.binary.display()))?;
        let started = Instant::now();
        let code = loop {
            if let Some(status) = child.try_wait()? {
                break status.code().unwrap_or(-1);
            }
            if started.elapsed() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{} did not finish in {} s", self.name, timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let text = std::fs::read_to_string(&log_path).unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(40).collect();
        Ok((code, tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
    }
}

/// A 20 x 15 x 10 mm box as binary STL: the model the slicer needs to make
/// a project. (ElegooSlicer 1.5 refuses to load a plain 10 mm cube.)
fn cube_stl() -> Vec<u8> {
    let p = |x: u8, y: u8, z: u8| {
        [
            f32::from(x) * 20.0,
            f32::from(y) * 15.0,
            f32::from(z) * 10.0,
        ]
    };
    let quads = [
        [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)],
        [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)],
        [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)],
        [p(0, 1, 0), p(0, 1, 1), p(1, 1, 1), p(1, 1, 0)],
        [p(0, 0, 0), p(0, 0, 1), p(0, 1, 1), p(0, 1, 0)],
        [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)],
    ];
    let mut out = vec![0u8; 80];
    out.extend_from_slice(&12u32.to_le_bytes());
    for [a, b, c, d] in quads {
        for tri in [[a, b, c], [a, c, d]] {
            // A normal of zero: readers compute it from the winding.
            out.extend_from_slice(&[0u8; 12]);
            for v in tri {
                for c in v {
                    out.extend_from_slice(&c.to_le_bytes());
                }
            }
            out.extend_from_slice(&[0, 0]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_versions_read_as_projects_write_them() {
        assert_eq!(project_version("01.05.03.05"), "1.5.3.5");
        assert_eq!(project_version("02.00.00.00"), "2.0.0.0");
        assert_eq!(
            conf_version("# x\n{\"app\": {\"version\": \"1.5.3.5\"}}").as_deref(),
            Some("1.5.3.5")
        );
    }

    /// Needs ElegooSlicer or OrcaSlicer installed.
    #[test]
    #[ignore]
    fn the_installed_cc2_presets_flatten() {
        let slicer = OrcaSlicer::find().unwrap().expect("a slicer");
        let m = slicer
            .preset(PresetKind::Machine, "Elegoo Centauri Carbon 2 0.4 nozzle")
            .unwrap()
            .unwrap();
        assert_eq!(m["printer_model"], "Elegoo Centauri Carbon 2");
        assert!(m.len() > 50);
        let f = slicer
            .preset(PresetKind::Filament, "Elegoo PLA @ECC2")
            .unwrap()
            .unwrap();
        assert!(f.contains_key("nozzle_temperature"));
        assert!(!slicer
            .presets(PresetKind::Process, "@Elegoo CC2 0.2 nozzle")
            .is_empty());
        let p = slicer
            .preset(
                PresetKind::Process,
                "0.10mm Standard @Elegoo CC2 0.2 nozzle",
            )
            .unwrap()
            .unwrap();
        let m2 = slicer
            .preset(PresetKind::Machine, "Elegoo Centauri Carbon 2 0.2 nozzle")
            .unwrap()
            .unwrap();
        let config = slicer.project_settings(&m2, &p, &[f.clone(), f]).unwrap();
        assert!(config.len() > 500, "{} keys", config.len());
        assert_eq!(
            config["printer_settings_id"],
            "Elegoo Centauri Carbon 2 0.2 nozzle"
        );
        assert_eq!(config["filament_settings_id"].as_array().unwrap().len(), 2);
    }
}
