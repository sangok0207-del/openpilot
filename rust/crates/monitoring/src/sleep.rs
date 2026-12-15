//! Port of comma openpilot 1.0 (v1.0, selfdrive/monitoring/policy.py)
//! `AlwaysOnSleepFilter` and the excessive sleep alert lockout.
use crate::DT_DMON;
use serde::Serialize;

pub const SLEEP_THRESH: f64 = 0.5;
pub const EXCESSIVE_SLEEP_ALERT_LOCKOUT_COUNT: u32 = 15;
pub const SLEEP_ALERT_1_CNT_COOLDOWN: f64 = 20.;
const ALWAYS_ON_SLEEP_MAX_WARNINGS: u32 = 3;
const ALWAYS_ON_SLEEP_MIN_TIME: f64 = 10.;
const ALWAYS_ON_SLEEP_ALERT_COOLDOWN: f64 = 60.;
const ALWAYS_ON_SLEEP_POSE_WINDOW: f64 = 5.;
const ALWAYS_ON_SLEEP_PHONE_THRESH: f64 = 0.1;
const ALWAYS_ON_SLEEP_POSE_RANGE_DEG: f64 = 15.;

fn frames(seconds: f64) -> u32 {
    (seconds / DT_DMON) as u32
}

/// Sleep warning shown even while openpilot is not engaged: the driver's eyes
/// stay closed with a steady head for 10 s, at most 3 times per drive, 60 s apart.
#[derive(Debug, Serialize)]
pub struct AlwaysOnSleepFilter {
    #[serde(skip)]
    pose_samples: Vec<[f64; 3]>,
    pub frames: u32,
    pub warning: bool,
    pub warning_cooldown: u32,
    pub warning_count: u32,
}

impl Default for AlwaysOnSleepFilter {
    fn default() -> Self {
        let window = frames(ALWAYS_ON_SLEEP_POSE_WINDOW) as usize + 1;
        Self {
            pose_samples: vec![[0.; 3]; window],
            frames: 0,
            warning: false,
            warning_cooldown: 0,
            warning_count: 0,
        }
    }
}

impl AlwaysOnSleepFilter {
    pub fn reset(&mut self) {
        self.frames = 0;
        self.warning = false;
    }

    pub fn update(&mut self, orientation: &[f64], sleep_prob: f64, phone_prob: f64) {
        let window = self.pose_samples.len();
        let mut sample = [0.; 3];
        for (slot, value) in sample.iter_mut().zip(orientation) {
            *slot = *value;
        }
        self.pose_samples[self.frames as usize % window] = sample;
        self.frames += 1;
        let filled = (self.frames as usize).min(window);
        let range = (0..3)
            .map(|axis| {
                let values = self.pose_samples[..filled].iter().map(|s| s[axis]);
                let hi = values.clone().fold(f64::NEG_INFINITY, f64::max);
                let lo = values.fold(f64::INFINITY, f64::min);
                hi - lo
            })
            .fold(0., f64::max);
        if sleep_prob <= SLEEP_THRESH
            || phone_prob > ALWAYS_ON_SLEEP_PHONE_THRESH
            || range > ALWAYS_ON_SLEEP_POSE_RANGE_DEG.to_radians()
        {
            self.frames = 0;
        }
    }

    pub fn update_warning(&mut self, enabled: bool) {
        self.warning_cooldown = self.warning_cooldown.saturating_sub(1);
        self.warning = enabled
            && self.warning_count < ALWAYS_ON_SLEEP_MAX_WARNINGS
            && self.warning_cooldown == 0
            && self.frames > frames(ALWAYS_ON_SLEEP_MIN_TIME);
        if self.warning {
            self.warning_count += 1;
            self.warning_cooldown = frames(ALWAYS_ON_SLEEP_ALERT_COOLDOWN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_steady_seconds_of_closed_eyes_warn_three_times_at_most() {
        let mut filter = AlwaysOnSleepFilter::default();
        let mut warnings = 0;
        for _ in 0..frames(400.) {
            filter.update(&[0.1, 0.0, 0.0], 0.9, 0.0);
            filter.update_warning(true);
            warnings += u32::from(filter.warning);
        }
        assert_eq!(warnings, 3);
    }

    #[test]
    fn the_first_warning_needs_ten_seconds() {
        let mut filter = AlwaysOnSleepFilter::default();
        for _ in 0..frames(10.) {
            filter.update(&[0.; 3], 0.9, 0.);
            filter.update_warning(true);
            assert!(!filter.warning);
        }
        filter.update(&[0.; 3], 0.9, 0.);
        filter.update_warning(true);
        assert!(filter.warning);
    }

    #[test]
    fn open_eyes_a_phone_or_a_moving_head_restart_the_count() {
        for (sleep, phone, swing) in [(0.4, 0., 0.), (0.9, 0.2, 0.), (0.9, 0., 0.5)] {
            let mut filter = AlwaysOnSleepFilter::default();
            for frame in 0..frames(30.) {
                let yaw = if frame % 2 == 0 { swing } else { 0. };
                filter.update(&[0., yaw, 0.], sleep, phone);
                filter.update_warning(true);
                assert!(!filter.warning);
            }
        }
    }

    #[test]
    fn no_warning_without_the_vision_policy() {
        let mut filter = AlwaysOnSleepFilter::default();
        for _ in 0..frames(30.) {
            filter.update(&[0.; 3], 0.9, 0.);
            filter.update_warning(false);
            assert!(!filter.warning);
        }
    }
}
