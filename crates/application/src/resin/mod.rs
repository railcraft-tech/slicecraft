//! Resin use cases: slice a model, read a slice file, and rewrite one with
//! new settings or in another format.

pub mod islands;
mod pipeline;
mod rewrite;
mod slice;
pub mod supports;

pub use pipeline::{run as run_pipeline, Progress};
pub use rewrite::{rewrite, RewriteRequest};
pub use slice::{slice, SliceRequest};
