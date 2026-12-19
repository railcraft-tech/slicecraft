use std::path::Path;

use anyhow::Result;
use slicecraft_domain::scene::Scene;

/// Mesh files: STL and 3MF.
pub trait MeshFiles: Sync {
    /// The objects of an STL (one) or of a 3MF build.
    fn read(&self, path: &Path) -> Result<Scene>;
    /// STL gets every solid part merged; 3MF keeps objects and parts.
    fn write(&self, scene: &Scene, path: &Path) -> Result<()>;
}
