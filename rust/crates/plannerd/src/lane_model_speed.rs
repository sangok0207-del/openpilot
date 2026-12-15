//! Continuous usable model horizon gate, final source lane_model_speed.py.

/// sangok: below this speed a predicted slowdown (end < start * 0.7) is normal
/// stop-and-go behind a lead car. Blocking lane MPC on it toggled lane/laneless
/// several times a minute in traffic, so the deceleration check only applies
/// above 60 km/h (40 km/h still toggled ~5 times a minute).
pub const DECEL_CHECK_MIN_SPEED: f64 = 60. / 3.6;
#[derive(Debug)]
pub struct LaneModelSpeedGuard {
    recovery_frames: u64,
    valid_frames: u64,
}

impl LaneModelSpeedGuard {
    pub const fn new(recovery_frames: u64) -> Self {
        Self {
            recovery_frames,
            valid_frames: 0,
        }
    }

    pub fn update(&mut self, ego: f64, start: f64, end: f64) -> bool {
        let valid = [ego, start, end].iter().all(|v| v.is_finite() && *v >= 0.)
            && start >= ego * 0.7
            && (ego < DECEL_CHECK_MIN_SPEED || end >= start * 0.7);
        self.valid_frames = if valid {
            self.valid_frames
                .saturating_add(1)
                .min(self.recovery_frames.saturating_add(1))
        } else {
            0
        };
        self.valid_frames > self.recovery_frames
    }
}

#[cfg(test)]
mod sangok_tests {
    use super::*;

    fn settled(guard: &mut LaneModelSpeedGuard, ego: f64, start: f64, end: f64) -> bool {
        (0..=20).map(|_| guard.update(ego, start, end)).last().unwrap()
    }

    #[test]
    fn predicted_slowdown_below_60_kmh_keeps_lane_mode() {
        let mut guard = LaneModelSpeedGuard::new(20);
        assert!(settled(&mut guard, 30. / 3.6, 30. / 3.6, 5. / 3.6));
    }

    #[test]
    fn predicted_slowdown_above_60_kmh_still_blocks_lane_mode() {
        let mut guard = LaneModelSpeedGuard::new(20);
        assert!(!settled(&mut guard, 80. / 3.6, 80. / 3.6, 20. / 3.6));
        assert!(settled(&mut guard, 80. / 3.6, 80. / 3.6, 75. / 3.6));
    }

    #[test]
    fn short_horizon_start_check_applies_at_every_speed() {
        let mut guard = LaneModelSpeedGuard::new(20);
        assert!(!settled(&mut guard, 30. / 3.6, 10. / 3.6, 10. / 3.6));
    }
}
