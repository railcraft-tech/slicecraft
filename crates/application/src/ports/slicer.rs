use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;

use crate::fdm::settings::Config;
use crate::task::Task;

/// Which kind of preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetKind {
    Machine,
    Process,
    Filament,
}

impl PresetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Machine => "printer",
            Self::Process => "process",
            Self::Filament => "filament",
        }
    }
}

/// What a headless slice made.
#[derive(Debug, Clone)]
pub struct SliceRun {
    /// The slicer's exit code; 0 is success.
    pub code: i32,
    /// `result.json`, when the slicer wrote one.
    pub result: Option<Value>,
    /// G-code files, `plate_N.gcode`, in plate order.
    pub gcode: Vec<PathBuf>,
    /// The slicer's own output, last lines.
    pub log: String,
}

/// An installed OrcaSlicer-family slicer: its presets and its command line.
pub trait FdmSlicer: Sync {
    /// The binary and the profile directories, for messages.
    fn describe(&self) -> String;
    /// The slicer's version as projects record it, for example `1.5.3.5`.
    fn version(&self) -> String;
    /// What its own projects say in `Application`, for example
    /// `ElegooSlicer-1.5.3.5`. It refuses projects from a newer version.
    fn application(&self) -> String;
    /// The preset called `name`, flattened through `inherits`; `None` when
    /// there is no such preset.
    fn preset(&self, kind: PresetKind, name: &str) -> Result<Option<Config>>;
    /// The preset that came with the slicer which `name` is or is made from:
    /// `name` itself, or the nearest such parent of a user's preset. `None`
    /// when `name` is not installed or comes from none.
    fn system_preset(&self, kind: PresetKind, name: &str) -> Option<String>;
    /// Names of presets of `kind` whose name contains `filter`.
    fn presets(&self, kind: PresetKind, filter: &str) -> Vec<String>;
    /// The complete project config the slicer itself makes from these
    /// flattened presets: one machine, one process, one filament per slot.
    /// The slicer derives keys (extruder maps, per-extruder lists) that the
    /// presets do not hold, so only it can make a config it will slice.
    fn project_settings(
        &self,
        machine: &Config,
        process: &Config,
        filaments: &[Config],
        task: &Task,
    ) -> Result<Config>;
    /// Slice every plate of `project` into `out_dir`. The slicer is stopped
    /// after `timeout`, or as soon as `task` is.
    fn slice(
        &self,
        project: &Path,
        out_dir: &Path,
        timeout: Duration,
        task: &Task,
    ) -> Result<SliceRun>;
}
