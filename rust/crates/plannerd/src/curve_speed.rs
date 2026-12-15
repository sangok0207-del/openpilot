//! Port of comma openpilot 1.0 `selfdrive/controls/lib/curve_speed.py`: an
//! acceleration offset for the model's (e2e) target when its own plan predicts
//! too much lateral acceleration within the next few seconds.
use crate::model::Model;

const ACCELERATION_DUE_TO_GRAVITY: f64 = 9.81;
const MAX_LAT_ACCEL: f64 = 2.8;
const MAX_ACCEL_OFFSET: f64 = 0.5;
const MAX_OFFSET_JERK: f64 = 0.5;
const LOOKAHEAD_TIME: f64 = 6.0;

#[derive(Debug)]
pub struct CurveSpeed {
    dt: f64,
    pub accel_offset: f64,
}

impl CurveSpeed {
    pub fn new(dt: f64) -> Self {
        Self {
            dt,
            accel_offset: 0.,
        }
    }

    pub fn reset(&mut self) {
        self.accel_offset = 0.;
    }

    pub fn update(&mut self, model: &Model, roll: f64) -> f64 {
        let mut target = 0.;
        for ((t, v), yaw_rate) in model
            .position
            .t
            .iter()
            .zip(&model.velocity.x)
            .zip(&model.orientation_rate.z)
        {
            let lat_accel = v * yaw_rate - ACCELERATION_DUE_TO_GRAVITY * roll;
            if *t < LOOKAHEAD_TIME && lat_accel.abs() >= MAX_LAT_ACCEL {
                target = -MAX_ACCEL_OFFSET;
                break;
            }
        }
        let step = MAX_OFFSET_JERK * self.dt;
        self.accel_offset = target.clamp(self.accel_offset - step, self.accel_offset + step);
        self.accel_offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(speed: f64, yaw_rate: f64, from: usize) -> Model {
        let mut model = Model::default();
        let times: Vec<f64> = (0..33).map(|i| 10. * (i as f64 / 32.).powi(2)).collect();
        model.position.t = times;
        model.velocity.x = vec![speed; 33];
        model.orientation_rate.z = (0..33).map(|i| if i >= from { yaw_rate } else { 0. }).collect();
        model
    }

    #[test]
    fn a_sharp_curve_ahead_slows_with_limited_jerk_and_recovers() {
        let mut curve_speed = CurveSpeed::new(0.05);
        let sharp = curve(20., 0.2, 20); // 4 m/s^2, ~3.9 s ahead
        assert!((curve_speed.update(&sharp, 0.) + 0.025).abs() < 1e-12);
        for _ in 0..40 {
            curve_speed.update(&sharp, 0.);
        }
        assert_eq!(curve_speed.accel_offset, -0.5);
        let straight = curve(20., 0., 0);
        curve_speed.update(&straight, 0.);
        assert!((curve_speed.accel_offset + 0.475).abs() < 1e-12);
    }

    #[test]
    fn a_gentle_or_far_curve_leaves_the_target_alone() {
        let mut curve_speed = CurveSpeed::new(0.05);
        assert_eq!(curve_speed.update(&curve(20., 0.1, 0), 0.), 0.); // 2 m/s^2
        assert_eq!(curve_speed.update(&curve(20., 0.3, 28), 0.), 0.); // ~7.6 s ahead
    }
}
