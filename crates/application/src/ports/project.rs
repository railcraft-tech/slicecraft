use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Serialize;
use slicecraft_domain::resin::project::ResinProject;
use slicecraft_domain::resin::{Preview, ResinSettings};

/// A resin slicer's project files: models placed on the plate, their
/// supports, and a picture.
pub trait ResinProjects {
    /// Write `project` to `path` with `picture` as its thumbnail. Returns
    /// the bytes written.
    fn write(&self, project: &ResinProject, picture: &Preview, path: &Path) -> Result<u64>;
    /// Read a project back, in plate coordinates.
    fn read(&self, path: &Path) -> Result<(ResinProject, Preview)>;
}

/// A resin slicer's print profiles, which hold the settings its projects
/// do not.
pub trait ResinProfiles {
    /// The slicer's own profile for the machine it calls `machine_name`,
    /// when the slicer is installed and has one.
    fn installed(&self, machine_name: &str) -> Option<PathBuf>;
    /// `template` (a profile of the slicer's) with `settings` in a profile
    /// named `name`, made the one in use: checked and ready to write. Its
    /// report's `path` is empty until it is written.
    fn make(&self, template: &Path, settings: &ResinSettings, name: &str) -> Result<MadeProfile>;
    /// Write a profile `make` made to `path`.
    fn write(&self, profile: &MadeProfile, path: &Path) -> Result<()>;
}

/// A profile made and not yet written.
#[derive(Debug, Clone)]
pub struct MadeProfile {
    /// The file's bytes.
    pub bytes: Vec<u8>,
    /// What it holds.
    pub report: ProfileWritten,
}

/// What writing a profile did.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProfileWritten {
    /// The profile file written.
    pub path: String,
    /// The profile it was made from.
    pub template: String,
    /// The machine the profile is for, as the slicer names it.
    pub machine: String,
    /// The name of the material profile holding the settings.
    pub material: String,
    /// Whether a material profile of that name was there and was replaced.
    pub replaced: bool,
    /// Settings the slicer cannot take as they are, and what was written instead.
    pub notes: Vec<String>,
}
