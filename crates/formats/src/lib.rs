//! File formats: meshes (STL, 3MF), FDM projects (OrcaSlicer 3MF), resin
//! slices (GOO), and CHITUBOX projects and profiles.
//!
//! Readers and writers stream. A mesh is read straight into its indexed
//! form, and a slice file is written layer by layer as the slicer makes
//! them, so memory stays at one layer per worker.

#![forbid(unsafe_code)]

pub mod bytes;
pub mod chitubox;
pub mod mesh_file;
pub mod orca;
pub mod outline;
mod parallel;
pub mod resin;
pub mod stl;
pub mod threemf;
mod zip_out;
