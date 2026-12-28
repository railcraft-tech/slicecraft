//! An installed ElegooSlicer or OrcaSlicer: the [`FdmSlicer`] port.
//!
//! - The binary comes from `SLICECRAFT_SLICER`, else `elegoo-slicer`,
//!   `orca-slicer`, `ElegooSlicer`, or `OrcaSlicer` on `PATH`.
//! - Presets are searched in the user's presets
//!   (`~/.config/<Slicer>/user/default`), then the user's updated system
//!   profiles (`~/.config/<Slicer>/system`), then the profiles shipped with
//!   the binary (`<install>/resources/profiles`, or
//!   `SLICECRAFT_SLICER_RESOURCES`). A preset is flattened through its
//!   `inherits` chain: a vendor's preset inherits from the same vendor's
//!   presets, or from the filament library every vendor shares, never from
//!   another vendor's preset of that name (`fdm_process_common` and
//!   `fdm_filament_pla` exist in most of them, with other values).

#![forbid(unsafe_code)]

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use slicecraft_application::fdm::settings::Config;
use slicecraft_application::ports::{FdmSlicer, PresetKind, SliceRun};
use slicecraft_application::task::Task;

/// An installed slicer.
pub struct OrcaSlicer {
    binary: PathBuf,
    /// `ElegooSlicer` or `OrcaSlicer`: the config directory's name.
    name: String,
    profile_dirs: Vec<PathBuf>,
    user_dir: Option<PathBuf>,
    /// The presets of each name, at most one per vendor, the one a bare name
    /// means first.
    index: HashMap<(Kind, String), Vec<Preset>>,
    version: String,
    stamp: Stamp,
    /// Project settings already made, by the presets they were made from.
    made: Mutex<HashMap<u64, Config>>,
}

/// The files an [`OrcaSlicer`] was read from, with when each last changed.
type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

/// Where a preset is, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Preset {
    /// The bundle's name (`Elegoo`); `None` for the user's own preset.
    vendor: Option<String>,
    path: PathBuf,
}

/// The bundle whose filament presets every vendor's may inherit from.
const LIBRARY: &str = "OrcaFilamentLibrary";

/// Settings that presets still write under an older name, and the name the
/// slicer gives them. It renames them in every preset of an `inherits` chain
/// before the child covers the parent, so the renaming cannot wait until the
/// chain is flat: there an old name in the child would lose to the new name in
/// the parent. Found by giving ElegooSlicer 1.5.3.5 every setting its vendors'
/// presets use and comparing what it wrote.
const RENAMED: &[(&str, &str)] = &[
    ("chamber_temperatures", "chamber_temperature"),
    ("extruder_clearance_max_radius", "extruder_clearance_radius"),
    ("machine_switch_extruder_time", "machine_tool_change_time"),
    (
        "prime_tower_extra_rib_length",
        "wipe_tower_extra_rib_length",
    ),
    ("prime_tower_fillet_wall", "wipe_tower_fillet_wall"),
    ("prime_tower_rib_width", "wipe_tower_rib_width"),
    (
        "rotate_solid_infill_direction",
        "solid_infill_rotate_template",
    ),
    ("sparse_infill_anchor", "infill_anchor"),
    ("thumbnail_size", "thumbnails"),
    ("wipe_tower_extruder", "wipe_tower_filament"),
];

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
        Ok(match Self::locate()? {
            Some(mut slicer) => {
                slicer.read_presets()?;
                Some(slicer)
            }
            None => None,
        })
    }

    /// [`OrcaSlicer::find`], giving `known` back when neither the slicer nor
    /// the list of its presets changed since. A long-running server sees a
    /// preset the user saves, and a slicer they install, at its next call.
    pub fn find_again(known: Option<Arc<Self>>) -> Result<Option<Arc<Self>>> {
        let Some(mut slicer) = Self::locate()? else {
            return Ok(None);
        };
        if let Some(known) = known.filter(|k| k.stamp == slicer.stamp) {
            return Ok(Some(known));
        }
        slicer.read_presets()?;
        Ok(Some(Arc::new(slicer)))
    }

    /// The installed slicer, its presets not read yet.
    fn locate() -> Result<Option<Self>> {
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
        let user_dir = config
            .as_ref()
            .map(|c| c.join("user").join("default"))
            .filter(|d| d.is_dir());
        // A directory changes when a file in it is added, renamed, or
        // removed. What is in a preset is read when it is asked for.
        let stamp = [binary.clone()]
            .into_iter()
            .chain(config.iter().map(|c| c.join(format!("{name}.conf"))))
            .chain(profile_dirs.iter().cloned())
            .chain(
                user_dir
                    .iter()
                    .flat_map(|u| ["machine", "process", "filament"].map(|k| u.join(k))),
            )
            .map(|path| {
                let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                (path, changed)
            })
            .collect();
        Ok(Some(Self {
            binary,
            name,
            profile_dirs,
            user_dir,
            index: HashMap::new(),
            version: "1.5.3.5".into(),
            stamp,
            made: Mutex::default(),
        }))
    }

    /// Index the presets, and read which version last ran.
    fn read_presets(&mut self) -> Result<()> {
        self.build_index()?;
        let conf = self
            .stamp
            .iter()
            .map(|(path, _)| path)
            .find(|p| p.extension().is_some_and(|e| e == "conf"));
        if let Some(version) = conf
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| conf_version(&text))
        {
            self.version = version;
        }
        Ok(())
    }

    /// Take in a preset, unless its vendor's is known from an earlier
    /// directory.
    fn index_preset(&mut self, kind: Kind, name: String, preset: Preset) {
        let known = self.index.entry((kind, name)).or_default();
        if known.iter().all(|p| p.vendor != preset.vendor) {
            known.push(preset);
        }
    }

    /// The preset `name` stands for: by itself, or as the parent of a preset
    /// of `vendor`.
    fn lookup(&self, kind: Kind, name: &str, vendor: Option<&str>) -> Option<&Preset> {
        let known = self.index.get(&(kind, name.to_string()))?;
        let of = |v: &str| known.iter().find(|p| p.vendor.as_deref() == Some(v));
        match vendor {
            Some(v) => of(v).or_else(|| of(LIBRARY)),
            None => known.first(),
        }
    }

    /// Index every preset by kind and name. Earlier directories win; of
    /// several vendors, a bare name means the slicer's own brand's.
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
                        self.index_preset(kind, name, Preset { vendor: None, path });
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
            let brand = self.name.trim_end_matches("Slicer").to_string();
            bundles.sort_by_key(|b| (b.file_stem().is_none_or(|s| *s != *brand), b.clone()));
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
                        let preset = Preset {
                            vendor: Some(vendor.clone()),
                            path: dir.join(&vendor).join(sub),
                        };
                        self.index_preset(kind, name.to_string(), preset);
                    }
                }
            }
        }
        Ok(())
    }

    /// The preset `name` with everything it inherits; `vendor` is whose
    /// preset asks for it as its parent.
    fn flatten(
        &self,
        kind: Kind,
        name: &str,
        vendor: Option<&str>,
        depth: usize,
    ) -> Result<Option<Config>> {
        if depth > 16 {
            bail!("preset '{name}' inherits more than 16 levels deep");
        }
        let Some(preset) = self.lookup(kind, name, vendor) else {
            return Ok(None);
        };
        let mut own = read_json(&preset.path)?;
        for (old, new) in RENAMED {
            if let Some(value) = own.remove(*old) {
                own.entry(*new).or_insert(value);
            }
        }
        let mut out = match own
            .get("inherits")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
        {
            Some(parent) => self
                .flatten(kind, parent, preset.vendor.as_deref(), depth + 1)?
                .with_context(|| match &preset.vendor {
                    Some(v) => format!(
                        "preset '{name}' of {v} inherits '{parent}', which neither {v} nor {LIBRARY} has"
                    ),
                    None => format!("preset '{name}' inherits '{parent}', which is not installed"),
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
        self.flatten(kind.into(), name, None, 0)
    }

    fn system_preset(&self, kind: PresetKind, name: &str) -> Option<String> {
        let mut name = name.to_string();
        for _ in 0..16 {
            let preset = self.lookup(kind.into(), &name, None)?;
            if preset.vendor.is_some() {
                return Some(name);
            }
            let own = read_json(&preset.path).ok()?;
            name = own
                .get("inherits")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())?
                .to_string();
        }
        None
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
        task: &Task,
    ) -> Result<Config> {
        let presets = {
            let mut hasher = DefaultHasher::new();
            for preset in [machine, process].into_iter().chain(filaments) {
                serde_json::to_string(preset)?.hash(&mut hasher);
            }
            hasher.finish()
        };
        if let Some(made) = self.made.lock().ok().and_then(|m| m.get(&presets).cloned()) {
            return Ok(made);
        }
        task.stage(&format!("{} is making the project settings", self.name));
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
                task,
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
        if let (Ok(config), Ok(mut made)) = (&result, self.made.lock()) {
            made.insert(presets, config.clone());
        }
        result
    }

    fn slice(
        &self,
        project: &Path,
        out_dir: &Path,
        timeout: Duration,
        task: &Task,
    ) -> Result<SliceRun> {
        std::fs::create_dir_all(out_dir)?;
        task.stage(&format!("{} is slicing", self.name));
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
            task,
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
    /// Run the slicer with `args` in `dir`, where it leaves its own log
    /// files, its output in `dir/slicer.log`, and stop it after `timeout` or
    /// when `task` is stopped. The exit code and the log's last lines.
    fn run(
        &self,
        args: &[String],
        dir: &Path,
        timeout: Duration,
        task: &Task,
    ) -> Result<(i32, String)> {
        let log_path = dir.join("slicer.log");
        let log = std::fs::File::create(&log_path)?;
        let mut child = Command::new(&self.binary)
            .args(args)
            .current_dir(dir)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .with_context(|| format!("cannot start {}", self.binary.display()))?;
        let started = Instant::now();
        let mut said = 0;
        let code = loop {
            if let Some(status) = child.try_wait()? {
                break status.code().unwrap_or(-1);
            }
            let late = started.elapsed() > timeout;
            if late || task.stopped().is_some() {
                let _ = child.kill();
                let _ = child.wait();
                task.check()?;
                bail!(
                    "{} did not finish in {} s. Its last output:\n{}",
                    self.name,
                    timeout.as_secs(),
                    log_tail(&log_path, 10)
                );
            }
            // A client that waits on a long slice sees that it goes on.
            let tens = started.elapsed().as_secs() / 10;
            if tens > said {
                said = tens;
                task.stage(&format!(
                    "{} has been running for {} s",
                    self.name,
                    tens * 10
                ));
            }
            std::thread::sleep(Duration::from_millis(if tens == 0 { 20 } else { 100 }));
        };
        Ok((code, log_tail(&log_path, 40)))
    }
}

/// The last `lines` lines of a log, whatever bytes the slicer put in it.
fn log_tail(path: &Path, lines: usize) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let tail: Vec<&str> = text.lines().rev().take(lines).collect();
    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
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
    use serde_json::json;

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

    /// An ElegooSlicer with the bundles `files` names as
    /// `(vendor, kind list, preset name, JSON)`, in a directory of its own.
    fn installed(test: &str, files: &[(&str, &str, &str, Value)]) -> (OrcaSlicer, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("slicecraft-orca-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut bundles: HashMap<&str, Map<String, Value>> = HashMap::new();
        for (vendor, list, name, json) in files {
            let sub = format!("{list}/{name}.json");
            let path = dir.join(vendor).join(&sub);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, json.to_string()).unwrap();
            bundles
                .entry(vendor)
                .or_default()
                .entry(*list)
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .unwrap()
                .push(json!({"name": name, "sub_path": sub}));
        }
        for (vendor, lists) in bundles {
            std::fs::write(
                dir.join(format!("{vendor}.json")),
                Value::Object(lists).to_string(),
            )
            .unwrap();
        }
        let mut slicer = OrcaSlicer {
            binary: "elegoo-slicer".into(),
            name: "ElegooSlicer".into(),
            profile_dirs: vec![dir.clone()],
            user_dir: None,
            index: HashMap::new(),
            version: String::new(),
            stamp: Vec::new(),
            made: Mutex::default(),
        };
        slicer.build_index().unwrap();
        (slicer, dir)
    }

    #[test]
    fn a_preset_inherits_from_its_own_vendor_then_from_the_shared_library() {
        let (slicer, dir) = installed(
            "vendors",
            &[
                // Alphabetically first, and it has a preset of every name.
                (
                    "Custom",
                    "process_list",
                    "common",
                    json!({"wall_loops": "3"}),
                ),
                (
                    "Custom",
                    "filament_list",
                    "fdm_pla",
                    json!({"density": "9"}),
                ),
                (
                    "Custom",
                    "process_list",
                    "Standard",
                    json!({"wall_loops": "7"}),
                ),
                (
                    "Elegoo",
                    "process_list",
                    "common",
                    json!({"wall_loops": "2"}),
                ),
                (
                    "Elegoo",
                    "process_list",
                    "Standard",
                    json!({"inherits": "common", "layer_height": "0.2"}),
                ),
                (
                    "Elegoo",
                    "filament_list",
                    "PLA",
                    json!({"inherits": "fdm_pla"}),
                ),
                (
                    "Elegoo",
                    "filament_list",
                    "Lost",
                    json!({"inherits": "only elsewhere"}),
                ),
                (
                    "Custom",
                    "filament_list",
                    "only elsewhere",
                    json!({"density": "1"}),
                ),
                (
                    LIBRARY,
                    "filament_list",
                    "fdm_pla",
                    json!({"density": "1.24"}),
                ),
            ],
        );
        let process = slicer
            .preset(PresetKind::Process, "Standard")
            .unwrap()
            .unwrap();
        assert_eq!(process["wall_loops"], "2", "Elegoo's own parent");
        assert_eq!(process["layer_height"], "0.2");
        let pla = slicer.preset(PresetKind::Filament, "PLA").unwrap().unwrap();
        assert_eq!(pla["density"], "1.24", "the shared library's");
        // Another vendor's preset is never a parent, whatever its name.
        let e = slicer
            .preset(PresetKind::Filament, "Lost")
            .unwrap_err()
            .to_string();
        assert!(e.contains("neither Elegoo nor"), "{e}");
        assert_eq!(
            slicer.presets(PresetKind::Process, "Standard"),
            ["Standard"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_older_name_in_a_preset_covers_the_newer_one_in_its_parent() {
        let machine = "machine_list";
        let (slicer, dir) = installed(
            "renamed",
            &[
                (
                    "Elegoo",
                    machine,
                    "common",
                    json!({"extruder_clearance_radius": "65"}),
                ),
                (
                    "Elegoo",
                    machine,
                    "CC2",
                    json!({"inherits": "common", "extruder_clearance_max_radius": "68"}),
                ),
            ],
        );
        let cc2 = slicer.preset(PresetKind::Machine, "CC2").unwrap().unwrap();
        assert_eq!(cc2["extruder_clearance_radius"], "68");
        assert!(!cc2.contains_key("extruder_clearance_max_radius"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_users_preset_leads_to_the_one_it_was_made_from() {
        let (mut slicer, dir) = installed(
            "user",
            &[(
                "Elegoo",
                "process_list",
                "Standard",
                json!({"wall_loops": "2"}),
            )],
        );
        let user = dir.join("user");
        std::fs::create_dir_all(user.join("process")).unwrap();
        for (name, parent) in [("Mine", "Standard"), ("Mine 2", "Mine"), ("Own", "")] {
            std::fs::write(
                user.join("process").join(format!("{name}.json")),
                json!({"name": name, "inherits": parent}).to_string(),
            )
            .unwrap();
        }
        slicer.user_dir = Some(user);
        slicer.build_index().unwrap();
        let system = |name: &str| slicer.system_preset(PresetKind::Process, name);
        assert_eq!(system("Standard").as_deref(), Some("Standard"));
        assert_eq!(system("Mine 2").as_deref(), Some("Standard"));
        assert_eq!((system("Own"), system("None such")), (None, None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_slicer_runs_in_its_own_directory_and_stops_with_the_task() {
        let dir = std::env::temp_dir().join(format!("slicecraft-orca-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut slicer, made) = installed("run", &[]);
        slicer.binary = "/bin/sh".into();
        let sh = |script: &str, timeout: u64, task: &Task| {
            slicer.run(
                &["-c".into(), script.into()],
                &dir,
                Duration::from_millis(timeout),
                task,
            )
        };
        let (code, log) = sh(
            "pwd > here.log; printf 'a\\377b\\n'; exit 3",
            5000,
            &Task::FREE,
        )
        .unwrap();
        assert_eq!(code, 3);
        assert_eq!(log, "a\u{FFFD}b", "a log that is not UTF-8 is still shown");
        assert!(dir.join("here.log").is_file(), "it writes where it runs");
        let e = sh("echo working on it; exec sleep 20", 300, &Task::FREE)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("did not finish") && e.contains("working on it"),
            "{e}"
        );
        let task = Task::default().within(Duration::from_millis(100));
        let e = sh("exec sleep 20", 60_000, &task).unwrap_err().to_string();
        assert_eq!(e, "stopped: the time limit passed");
        for d in [dir, made] {
            let _ = std::fs::remove_dir_all(d);
        }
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
        // From Elegoo's own fdm_process_common, not Custom's.
        let standard = slicer
            .preset(
                PresetKind::Process,
                "0.20mm Standard @Elegoo CC2 0.4 nozzle",
            )
            .unwrap()
            .unwrap();
        assert_eq!(standard["default_acceleration"], "10000");
        assert_eq!(standard["wall_loops"], "2");
        assert_eq!(standard["outer_wall_line_width"], "0.42");
        let config = slicer
            .project_settings(&m2, &p, &[f.clone(), f], &Task::FREE)
            .unwrap();
        assert!(config.len() > 500, "{} keys", config.len());
        assert_eq!(
            config["printer_settings_id"],
            "Elegoo Centauri Carbon 2 0.2 nozzle"
        );
        assert_eq!(config["filament_settings_id"].as_array().unwrap().len(), 2);
    }
}
