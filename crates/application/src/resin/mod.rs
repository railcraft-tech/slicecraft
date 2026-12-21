//! Resin use cases: slice a model, read a slice file, rewrite one with new
//! settings or in another format, add supports, and write a slicer project.

pub mod cavities;
pub mod islands;
mod layers;
mod pipeline;
pub mod project;
mod rewrite;
mod slice;
pub mod supports;

pub use pipeline::{run as run_pipeline, Progress};
pub use rewrite::{rewrite, RewriteRequest};
pub use slice::{slice, SliceRequest};
