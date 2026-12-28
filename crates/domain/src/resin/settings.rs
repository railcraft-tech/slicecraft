//! Exposure and motion settings of a resin print.

use serde::{Deserialize, Serialize};

/// Everything a resin file stores about how to print, independent of the
/// file format. Times are seconds, distances millimetres, speeds mm/min.
///
/// Motion has two stages, as Chitubox's TSMC: the plate lifts `lift_height`
/// at `lift_speed`, then `lift_height2` at `lift_speed2`; it comes back
/// `retract_height2` at `retract_speed2`, then the rest at `retract_speed`.
/// A height of 0 turns a stage off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ResinSettings {
    /// Layer thickness, mm.
    pub layer_height: f64,
    /// Layers cured with the bottom exposure.
    pub bottom_layers: u32,
    /// Layers after the bottom whose exposure steps down linearly to `exposure`.
    pub transition_layers: u32,
    /// Seconds of light per normal layer.
    pub exposure: f64,
    /// Seconds of light per bottom layer.
    pub bottom_exposure: f64,
    /// Seconds dark before a layer (older firmware; zeroed when waits are set).
    pub light_off_delay: f64,
    /// Seconds dark before a bottom layer.
    pub bottom_light_off_delay: f64,
    /// Seconds of rest after the retract, before the light.
    pub wait_before_cure: f64,
    /// Rest before the light on bottom layers, s.
    pub bottom_wait_before_cure: f64,
    /// Seconds of rest after the light, before the lift.
    pub wait_after_cure: f64,
    /// Rest after the light on bottom layers, s.
    pub bottom_wait_after_cure: f64,
    /// Seconds of rest at the top of the lift.
    pub wait_after_lift: f64,
    /// Rest at the top of the lift on bottom layers, s.
    pub bottom_wait_after_lift: f64,
    /// First lift stage, mm (tilt vat: fixed 0.05).
    pub lift_height: f64,
    /// First lift stage speed, mm/min (tilt vat: fixed 0.05).
    pub lift_speed: f64,
    /// Second lift stage, mm (tilt vat: 0).
    pub lift_height2: f64,
    /// Second lift stage speed, mm/min.
    pub lift_speed2: f64,
    /// First lift stage on bottom layers, mm.
    pub bottom_lift_height: f64,
    /// First lift stage speed on bottom layers, mm/min.
    pub bottom_lift_speed: f64,
    /// Second lift stage on bottom layers, mm.
    pub bottom_lift_height2: f64,
    /// Second lift stage speed on bottom layers, mm/min.
    pub bottom_lift_speed2: f64,
    /// Speed of the first, fast part of the way back, mm/min.
    pub retract_speed: f64,
    /// Slow final approach, mm.
    pub retract_height2: f64,
    /// Slow final approach speed, mm/min.
    pub retract_speed2: f64,
    /// Fast retract speed on bottom layers, mm/min.
    pub bottom_retract_speed: f64,
    /// Slow final approach on bottom layers, mm.
    pub bottom_retract_height2: f64,
    /// Slow final approach speed on bottom layers, mm/min.
    pub bottom_retract_speed2: f64,
    /// UV power of normal layers, 0..255.
    pub light_pwm: u8,
    /// UV power of bottom layers, 0..255.
    pub bottom_light_pwm: u8,
    /// Grey levels on edge pixels: 1 (off), 2, 4, 8, or 16.
    pub anti_aliasing: u32,
    /// Resin price per litre, for the cost estimate.
    pub resin_price_per_litre: f64,
    /// Resin density, g/ml, for the weight estimate.
    pub resin_density: f64,
}

/// Lift, retract, and speed a tilt-vat printer's firmware expects.
pub const TILT_VAT_MOTION: f64 = 0.05;

/// Far more bottom or transition layers than any print has; past it the
/// number is a mistake.
const MAX_SPECIAL_LAYERS: u32 = 1000;

impl Default for ResinSettings {
    /// Elegoo standard resin at 50 µm, as Chitubox's Saturn 4 Ultra 16K
    /// profile sets it.
    fn default() -> Self {
        Self {
            layer_height: 0.05,
            bottom_layers: 5,
            transition_layers: 0,
            exposure: 2.3,
            bottom_exposure: 32.0,
            light_off_delay: 0.0,
            bottom_light_off_delay: 0.0,
            wait_before_cure: 1.2,
            bottom_wait_before_cure: 1.2,
            wait_after_cure: 0.0,
            bottom_wait_after_cure: 0.0,
            wait_after_lift: 0.0,
            bottom_wait_after_lift: 0.0,
            lift_height: 3.0,
            lift_speed: 60.0,
            lift_height2: 4.0,
            lift_speed2: 180.0,
            bottom_lift_height: 3.0,
            bottom_lift_speed: 60.0,
            bottom_lift_height2: 4.0,
            bottom_lift_speed2: 180.0,
            retract_speed: 180.0,
            retract_height2: 3.0,
            retract_speed2: 60.0,
            bottom_retract_speed: 180.0,
            bottom_retract_height2: 3.0,
            bottom_retract_speed2: 60.0,
            light_pwm: 255,
            bottom_light_pwm: 255,
            anti_aliasing: 4,
            resin_price_per_litre: 30.0,
            resin_density: 1.1,
        }
    }
}

impl ResinSettings {
    /// The motion a tilt-vat printer needs: lift and retract 0.05 mm at
    /// 0.05 mm/min, no second stage, and rests instead of a light-off delay.
    /// Timing comes from the wait times only.
    pub fn for_tilt_vat(mut self) -> Self {
        for v in [
            &mut self.lift_height,
            &mut self.lift_speed,
            &mut self.bottom_lift_height,
            &mut self.bottom_lift_speed,
            &mut self.retract_speed,
            &mut self.bottom_retract_speed,
        ] {
            *v = TILT_VAT_MOTION;
        }
        for v in [
            &mut self.lift_height2,
            &mut self.lift_speed2,
            &mut self.bottom_lift_height2,
            &mut self.bottom_lift_speed2,
            &mut self.retract_height2,
            &mut self.retract_speed2,
            &mut self.bottom_retract_height2,
            &mut self.bottom_retract_speed2,
            &mut self.light_off_delay,
            &mut self.bottom_light_off_delay,
        ] {
            *v = 0.0;
        }
        self
    }

    /// Whether the print is timed by its waits rather than by a light-off
    /// delay: any wait, bottom or normal, is set. Printers take one or the
    /// other, so with waits the light-off delay does nothing.
    pub fn uses_waits(&self) -> bool {
        [
            self.wait_before_cure,
            self.wait_after_cure,
            self.wait_after_lift,
            self.bottom_wait_before_cure,
            self.bottom_wait_after_cure,
            self.bottom_wait_after_lift,
        ]
        .iter()
        .any(|w| *w > 0.0)
    }

    /// Checks the numbers a printer would refuse or misprint.
    pub fn check(&self) -> Result<(), String> {
        let positive = [
            ("layer_height", self.layer_height),
            ("exposure", self.exposure),
            ("bottom_exposure", self.bottom_exposure),
            ("retract_speed", self.retract_speed),
            ("bottom_retract_speed", self.bottom_retract_speed),
        ];
        for (name, v) in positive {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("{name} must be greater than 0, not {v}"));
            }
        }
        let not_negative = [
            ("light_off_delay", self.light_off_delay),
            ("bottom_light_off_delay", self.bottom_light_off_delay),
            ("wait_before_cure", self.wait_before_cure),
            ("bottom_wait_before_cure", self.bottom_wait_before_cure),
            ("wait_after_cure", self.wait_after_cure),
            ("bottom_wait_after_cure", self.bottom_wait_after_cure),
            ("wait_after_lift", self.wait_after_lift),
            ("bottom_wait_after_lift", self.bottom_wait_after_lift),
            ("resin_price_per_litre", self.resin_price_per_litre),
            ("resin_density", self.resin_density),
        ];
        // A motion stage: a height of 0 turns it off, else it needs a speed.
        let stages = [
            ("lift", "", self.lift_height, self.lift_speed),
            ("lift", "2", self.lift_height2, self.lift_speed2),
            (
                "bottom_lift",
                "",
                self.bottom_lift_height,
                self.bottom_lift_speed,
            ),
            (
                "bottom_lift",
                "2",
                self.bottom_lift_height2,
                self.bottom_lift_speed2,
            ),
            ("retract", "2", self.retract_height2, self.retract_speed2),
            (
                "bottom_retract",
                "2",
                self.bottom_retract_height2,
                self.bottom_retract_speed2,
            ),
        ];
        let refuse = |name: &str, v: f64| Err(format!("{name} must be 0 or more, not {v}"));
        for (name, v) in not_negative {
            if !(v.is_finite() && v >= 0.0) {
                return refuse(name, v);
            }
        }
        for (stage, n, height, speed) in stages {
            if !(height.is_finite() && height >= 0.0) {
                return refuse(&format!("{stage}_height{n}"), height);
            }
            if !(speed.is_finite() && speed >= 0.0) {
                return refuse(&format!("{stage}_speed{n}"), speed);
            }
            if height > 0.0 && speed == 0.0 {
                return Err(format!(
                    "{stage}_speed{n} must be greater than 0 while {stage}_height{n} is {height}"
                ));
            }
        }
        if !(0.01..=0.3).contains(&self.layer_height) {
            return Err(format!(
                "layer_height {} mm is outside 0.01..0.3 mm",
                self.layer_height
            ));
        }
        for (name, n) in [
            ("bottom_layers", self.bottom_layers),
            ("transition_layers", self.transition_layers),
        ] {
            if n > MAX_SPECIAL_LAYERS {
                return Err(format!(
                    "{name} must be at most {MAX_SPECIAL_LAYERS}, not {n}"
                ));
            }
        }
        if ![1, 2, 4, 8, 16].contains(&self.anti_aliasing) {
            return Err(format!(
                "anti_aliasing must be 1, 2, 4, 8, or 16, not {}",
                self.anti_aliasing
            ));
        }
        Ok(())
    }

    /// Change one setting by name, from JSON, as `resin set` and scripts do.
    pub fn set(&mut self, key: &str, value: &serde_json::Value) -> Result<(), String> {
        let mut map = serde_json::to_value(&*self).map_err(|e| e.to_string())?;
        let object = map.as_object_mut().expect("settings are an object");
        if !object.contains_key(key) {
            return Err(format!(
                "unknown setting '{key}'. Known: {}",
                object.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        object.insert(key.to_string(), value.clone());
        *self = serde_json::from_value(map).map_err(|e| format!("{key}: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_pass_their_own_check_and_set_finds_keys() {
        let mut s = ResinSettings::default();
        s.check().unwrap();
        s.set("exposure", &serde_json::json!(2.5)).unwrap();
        assert_eq!(s.exposure, 2.5);
        assert!(s.set("exposre", &serde_json::json!(1)).is_err());
        assert!(s.set("bottom_layers", &serde_json::json!("x")).is_err());
    }

    #[test]
    fn values_that_misprint_are_refused_by_name() {
        for (key, value) in [
            ("wait_before_cure", serde_json::json!(-5)),
            ("transition_layers", serde_json::json!(u32::MAX)),
            ("bottom_layers", serde_json::json!(5000)),
            ("retract_speed2", serde_json::json!(0)),
            ("bottom_lift_height", serde_json::json!(-1)),
            ("resin_density", serde_json::json!(-1)),
            ("retract_speed", serde_json::json!(0)),
        ] {
            let mut s = ResinSettings::default();
            s.set(key, &value).unwrap();
            let err = s.check().unwrap_err();
            assert!(err.contains(key), "{key}: {err}");
        }
        ResinSettings::default().for_tilt_vat().check().unwrap();
        // A stage that is off needs no speed.
        let off = ResinSettings {
            retract_height2: 0.0,
            retract_speed2: 0.0,
            ..ResinSettings::default()
        };
        off.check().unwrap();
    }

    #[test]
    fn a_light_off_delay_counts_only_without_waits() {
        let time = |wait: f64, delay: f64| {
            let s = ResinSettings {
                wait_before_cure: wait,
                bottom_wait_before_cure: wait,
                light_off_delay: delay,
                bottom_light_off_delay: delay,
                ..ResinSettings::default()
            };
            crate::resin::PrintPlan::new(&s, 1.0).duration(&s, None)
        };
        assert_eq!(time(2.0, 5.0), time(2.0, 0.0));
        assert!((time(0.0, 5.0) - time(0.0, 0.0) - 100.0).abs() < 1e-6);
    }
}
