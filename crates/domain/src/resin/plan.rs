//! Per-layer heights and exposures, and the time and resin a print takes.

use serde::Serialize;

use super::ResinSettings;

/// One layer as the printer runs it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LayerPlan {
    pub index: u32,
    /// Height of the layer's top, millimetres.
    pub z: f64,
    /// Height the slicer cuts the mesh at: the middle of the layer.
    pub cut_z: f64,
    pub exposure: f64,
    pub bottom: bool,
}

/// All layers of a print.
#[derive(Debug, Clone, Serialize)]
pub struct PrintPlan {
    pub layers: Vec<LayerPlan>,
}

impl PrintPlan {
    /// Layers for a model `height` millimetres tall.
    pub fn new(settings: &ResinSettings, height: f64) -> Self {
        let h = settings.layer_height;
        // A layer exists when its cut, at its middle, is inside the model:
        // a top in the lower half of a layer would leave that layer empty.
        let count = if height > 0.0 {
            (height / h - 0.5 - 1e-9).ceil().max(1.0) as u32
        } else {
            0
        };
        let layers = (0..count)
            .map(|i| {
                let z = f64::from(i + 1) * h;
                LayerPlan {
                    index: i,
                    z: round_um(z),
                    // Never above the model's top, so a thin model still prints.
                    cut_z: (z - h / 2.0).min(height - 1e-4),
                    exposure: exposure(settings, i),
                    bottom: i < settings.bottom_layers,
                }
            })
            .collect();
        Self { layers }
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Seconds the whole print takes: motion, rests, and light. A tilt-vat
    /// printer ignores the Z lift; `tilt` is its peel cycle per layer.
    pub fn duration(&self, s: &ResinSettings, tilt: Option<f64>) -> f64 {
        self.layers.iter().map(|l| layer_seconds(s, l, tilt)).sum()
    }
}

/// Exposure of layer `i`: bottom, then a linear step down over the
/// transition layers, then normal.
pub fn exposure(s: &ResinSettings, i: u32) -> f64 {
    if i < s.bottom_layers {
        return s.bottom_exposure;
    }
    let t = i - s.bottom_layers;
    if t < s.transition_layers {
        let step = (s.bottom_exposure - s.exposure) / (f64::from(s.transition_layers) + 1.0);
        return round_ms(s.bottom_exposure - step * (f64::from(t) + 1.0));
    }
    s.exposure
}

fn layer_seconds(s: &ResinSettings, l: &LayerPlan, tilt: Option<f64>) -> f64 {
    let b = l.bottom;
    let pick = |bottom: f64, normal: f64| if b { bottom } else { normal };
    let move_s = |dist: f64, speed: f64| {
        if dist > 0.0 && speed > 0.0 {
            dist / speed * 60.0
        } else {
            0.0
        }
    };
    let lift1 = pick(s.bottom_lift_height, s.lift_height);
    let lift2 = pick(s.bottom_lift_height2, s.lift_height2);
    let total = lift1 + lift2;
    let retract2 = pick(s.bottom_retract_height2, s.retract_height2).min(total);
    let up = move_s(lift1, pick(s.bottom_lift_speed, s.lift_speed))
        + move_s(lift2, pick(s.bottom_lift_speed2, s.lift_speed2));
    let down = move_s(
        total - retract2,
        pick(s.bottom_retract_speed, s.retract_speed),
    ) + move_s(retract2, pick(s.bottom_retract_speed2, s.retract_speed2));
    let rests = if s.uses_waits() {
        pick(s.bottom_wait_before_cure, s.wait_before_cure)
            + pick(s.bottom_wait_after_cure, s.wait_after_cure)
            + pick(s.bottom_wait_after_lift, s.wait_after_lift)
    } else {
        pick(s.bottom_light_off_delay, s.light_off_delay)
    };
    tilt.unwrap_or(up + down) + rests + l.exposure
}

fn round_um(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

fn round_ms(v: f64) -> f64 {
    (v * 1e3).round() / 1e3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_cover_the_height_and_cut_in_their_middle() {
        let s = ResinSettings::default();
        assert_eq!(s.bottom_layers, 5);
        let p = PrintPlan::new(&s, 1.0);
        assert_eq!(p.len(), 20);
        assert_eq!(p.layers[0].z, 0.05);
        assert!((p.layers[0].cut_z - 0.025).abs() < 1e-12);
        assert_eq!(p.layers[19].z, 1.0);
        assert!(p.layers[4].bottom && !p.layers[5].bottom);
    }

    #[test]
    fn the_last_layer_is_cut_inside_the_model() {
        let s = ResinSettings::default();
        // 1.02 mm: a 21st layer would be cut at 1.025, above the top.
        assert_eq!(PrintPlan::new(&s, 1.02).len(), 20);
        assert_eq!(PrintPlan::new(&s, 1.03).len(), 21);
        assert_eq!(PrintPlan::new(&s, 0.01).len(), 1);
        assert_eq!(PrintPlan::new(&s, 0.0).len(), 0);
        for h in [0.01, 0.3, 1.0, 1.02, 1.03, 7.77] {
            let p = PrintPlan::new(&s, h);
            assert!(p.layers.last().unwrap().cut_z < h, "{h}");
        }
    }

    #[test]
    fn exposure_steps_down_through_the_transition() {
        let s = ResinSettings {
            bottom_layers: 2,
            transition_layers: 3,
            bottom_exposure: 22.0,
            exposure: 2.0,
            ..ResinSettings::default()
        };
        let e: Vec<f64> = (0..7).map(|i| exposure(&s, i)).collect();
        assert_eq!(e, vec![22.0, 22.0, 17.0, 12.0, 7.0, 2.0, 2.0]);
    }

    #[test]
    fn a_print_takes_its_moves_and_light() {
        let s = ResinSettings {
            bottom_layers: 0,
            transition_layers: 0,
            exposure: 2.0,
            wait_before_cure: 0.5,
            ..ResinSettings::default()
        };
        let p = PrintPlan::new(&s, 0.05);
        // 3 mm at 60 + 4 at 180, back 4 at 180 + 3 at 60, 0.5 s rest, 2 s light.
        let expected = 3.0 + 4.0 / 3.0 + 4.0 / 3.0 + 3.0 + 0.5 + 2.0;
        assert!((p.duration(&s, None) - expected).abs() < 1e-9);
        assert!((p.duration(&s, Some(3.0)) - (3.0 + 0.5 + 2.0)).abs() < 1e-9);
    }
}
