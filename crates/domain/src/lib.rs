//! Nouns and rules for slicecraft: meshes, printers, print settings, and the
//! slicing algorithms. No filesystem, process, network, or clock.
//!
//! Codecs that need a byte stream live in the `formats` crate. The domain
//! hands them layers through [`resin::RunSink`], one row at a time, so a
//! whole layer bitmap never has to exist in memory.

#![forbid(unsafe_code)]

pub mod fdm;
pub mod geometry;
pub mod mesh;
pub mod printer;
pub mod resin;
pub mod resize;
pub mod scene;
pub mod sets;
pub mod units;
pub mod view;
