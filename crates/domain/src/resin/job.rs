//! What a slice file is made from, and what slicing found.

use serde::Serialize;

use super::{Plate, PrintPlan, ResinSettings};

/// A small RGB picture of the print, as file headers carry.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// Row-major RGB, three bytes a pixel.
    pub rgb: Vec<u8>,
}

impl Preview {
    pub fn blank(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgb: vec![0; (width * height * 3) as usize],
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 3) as usize;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// Nearest-neighbour resize into `width` x `height`, keeping the aspect
    /// ratio and centring on black.
    pub fn fit(&self, width: u32, height: u32) -> Self {
        let mut out = Self::blank(width, height);
        if self.width == 0 || self.height == 0 {
            return out;
        }
        let scale = (f64::from(width) / f64::from(self.width))
            .min(f64::from(height) / f64::from(self.height));
        let (w, h) = (
            (f64::from(self.width) * scale).round() as u32,
            (f64::from(self.height) * scale).round() as u32,
        );
        let (ox, oy) = ((width - w.min(width)) / 2, (height - h.min(height)) / 2);
        for y in 0..h.min(height) {
            let sy = ((f64::from(y) + 0.5) / scale) as u32;
            for x in 0..w.min(width) {
                let sx = ((f64::from(x) + 0.5) / scale) as u32;
                let p = self.pixel(sx.min(self.width - 1), sy.min(self.height - 1));
                let i = (((oy + y) * width + ox + x) * 3) as usize;
                out.rgb[i..i + 3].copy_from_slice(&p);
            }
        }
        out
    }
}

/// Everything a writer needs before the first layer.
#[derive(Debug, Clone)]
pub struct SliceJob {
    pub machine_name: String,
    pub plate: Plate,
    /// The LCD mirrors the image; set the file's mirror flag.
    pub mirrored: bool,
    pub settings: ResinSettings,
    pub plan: PrintPlan,
    /// Large first, then small. Writers resize to their own sizes.
    pub previews: Vec<Preview>,
}

/// What slicing found, for the header and the report.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct SliceSummary {
    /// Layers in the file.
    pub layers: u32,
    /// Height of the last layer's top, mm.
    pub height_mm: f64,
    /// Estimated print time: motion or tilt cycles, rests, and light.
    pub print_seconds: f64,
    /// Cured volume, mm³.
    pub volume_mm3: f64,
    /// Cured volume, ml.
    pub volume_ml: f64,
    /// Resin weight from `resin_density`, g.
    pub grams: f64,
    /// Resin cost from `resin_price_per_litre`.
    pub cost: f64,
    /// Layers with nothing lit, which a printer may refuse.
    pub empty_layers: Vec<u32>,
    /// Largest lit area of any layer, mm².
    pub max_area_mm2: f64,
}

impl SliceSummary {
    /// Volume, weight, and cost from the summed layer areas.
    pub fn finish_material(&mut self, settings: &ResinSettings) {
        self.volume_ml = self.volume_mm3 / 1000.0;
        self.grams = self.volume_ml * settings.resin_density;
        self.cost = self.volume_ml / 1000.0 * settings.resin_price_per_litre;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_the_aspect_and_centres() {
        let mut p = Preview::blank(4, 2);
        p.rgb.iter_mut().for_each(|v| *v = 200);
        let f = p.fit(8, 8);
        assert_eq!(f.pixel(0, 0), [0, 0, 0]);
        assert_eq!(f.pixel(0, 2), [200, 200, 200]);
        assert_eq!(f.pixel(7, 5), [200, 200, 200]);
        assert_eq!(f.pixel(7, 6), [0, 0, 0]);
    }
}
