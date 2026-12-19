//! Resin use cases: slice a model, read a slice file, and rewrite one with
//! new settings or in another format.

mod pipeline;
mod rewrite;
mod slice;

pub use pipeline::{run as run_pipeline, Progress};
pub use rewrite::{rewrite, RewriteRequest};
pub use slice::{slice, SliceRequest};
