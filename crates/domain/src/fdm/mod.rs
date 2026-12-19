//! Filament (FDM) printing: filaments, colours, and the multi-material
//! assignment of objects and parts to slots.

mod color;
pub mod gcode;
pub mod paint;
pub mod region;
pub mod surface;

pub use color::Color;

use serde::{Deserialize, Serialize};

/// One filament slot of the printer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Filament {
    /// 1-based slot, as the slicer and the printer number them.
    pub slot: u32,
    /// PLA, PETG, ABS, ASA, TPU, PA-CF, ...
    pub material: String,
    /// The filament's colour.
    pub color: Color,
    /// The slicer preset, for example `Elegoo PLA @CC2`.
    #[serde(default)]
    pub preset: Option<String>,
}
