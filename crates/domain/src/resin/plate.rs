//! The LCD mask: pixels and how model millimetres map onto them.

use serde::{Deserialize, Serialize};

use crate::geometry::Bounds;

/// The mask of a resin printer.
///
/// Model space puts the centre of the LCD at X = Y = 0, as Chitubox does,
/// with X along the long side. Image rows go down, so model +Y is a smaller
/// row. Pixels need not be square: the Saturn 4 Ultra 16K has 14 x 19 µm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plate {
    /// Pixels along X, the long side.
    pub width_px: u32,
    /// Pixels along Y.
    pub height_px: u32,
    /// Pixel pitch along X and Y, millimetres.
    pub pixel_mm: [f64; 2],
    /// Build height, millimetres.
    pub height_mm: f64,
    /// Mirror the image left to right when rasterising. Printers that only
    /// flag their mirrored LCD in the file leave this false.
    #[serde(default)]
    pub mirror_x: bool,
    /// Mirror the image top to bottom when rasterising.
    #[serde(default)]
    pub mirror_y: bool,
}

impl Plate {
    /// Width and depth of the lit area, millimetres.
    pub fn size_mm(&self) -> [f64; 2] {
        [
            f64::from(self.width_px) * self.pixel_mm[0],
            f64::from(self.height_px) * self.pixel_mm[1],
        ]
    }

    /// Pixel coordinates (column, row, both fractional) of a model point.
    pub fn to_px(&self, x: f64, y: f64) -> (f64, f64) {
        let mut px = x / self.pixel_mm[0] + f64::from(self.width_px) / 2.0;
        let mut py = f64::from(self.height_px) / 2.0 - y / self.pixel_mm[1];
        if self.mirror_x {
            px = f64::from(self.width_px) - px;
        }
        if self.mirror_y {
            py = f64::from(self.height_px) - py;
        }
        (px, py)
    }

    /// Whether `bounds` fits on the plate and under the build height.
    pub fn fits(&self, bounds: &Bounds) -> Result<(), String> {
        let [w, d] = self.size_mm();
        let eps = 1e-6;
        if bounds.is_empty() {
            return Err("the model is empty".into());
        }
        if bounds.min[0] < -w / 2.0 - eps
            || bounds.max[0] > w / 2.0 + eps
            || bounds.min[1] < -d / 2.0 - eps
            || bounds.max[1] > d / 2.0 + eps
        {
            return Err(format!(
                "the model spans X {:.2}..{:.2} and Y {:.2}..{:.2} mm; the plate is {:.2} x {:.2} mm centred on 0",
                bounds.min[0], bounds.max[0], bounds.min[1], bounds.max[1], w, d
            ));
        }
        if bounds.max[2] > self.height_mm + eps {
            return Err(format!(
                "the model is {:.2} mm tall; the printer builds {:.2} mm",
                bounds.max[2], self.height_mm
            ));
        }
        Ok(())
    }
}
