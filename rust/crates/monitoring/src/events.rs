use crate::scalar::{max, min};
use crate::{AlertLevel, DriverMonitoring, Input, Policy};
/// The event policy only needs vehicle state and the interaction edge.
#[derive(Clone, Copy)]
pub(crate) struct EventInput {
    pub enabled: bool,
    pub wrong_gear: bool,
    pub low_speed: bool,
    pub interacting: bool,
}

impl From<&Input> for EventInput {
    fn from(input: &Input) -> Self {
        Self {
            enabled: input.enabled,
            wrong_gear: input.wrong_gear,
            low_speed: input.car_speed < 2.8,
            interacting: input.steering_pressed || input.gas_pressed,
        }
    }
}

impl DriverMonitoring {
    pub(crate) fn update_events(&mut self, input: EventInput) {
        self.always_on_sleep
            .update_warning(self.active_policy == Policy::Vision);
        self.sleep_alert_1_cnt_cooldown = self.sleep_alert_1_cnt_cooldown.saturating_sub(1);
        let alert_level_prev = self.alert_level;
        self.alert_level = AlertLevel::None;
        self.driver_interacting = input.interacting;
        if self.alert_3_cnt >= 2 || self.no_response_cnt >= 1 {
            self.too_distracted = true;
        }
        if self.too_distracted && !self.lockout_until_restart() {
            self.lockout_time += 1;
            if self.lockout_time > 36000 {
                self.too_distracted = false;
                self.alert_3_cnt = 0;
                self.cnt_since_alert_3 = 0;
                self.no_response_cnt = 0;
                self.lockout_time = 0;
            }
        }
        let always_on_valid = self.always_on && !input.wrong_gear;
        if (self.driver_interacting
            && self.awareness > 0.
            && self.active_policy == Policy::Wheeltouch)
            || (!input.enabled && (!always_on_valid || self.awareness <= 0.))
        {
            self.reset_awareness();
            return;
        }
        let awareness_prev = self.awareness;
        let reaching_alert_1 = self.awareness - self.step_change <= self.threshold_alert_1;
        let reaching_alert_3 = self.awareness - self.step_change <= 0.;
        let lowspeed_exemption = input.low_speed && reaching_alert_1;
        let always_on_exemption = always_on_valid && !input.enabled && reaching_alert_3;
        if self.awareness > 0.
            && ((self.driver_distraction_filter < 0.37 && self.face_detected && self.pose.low_std)
                || lowspeed_exemption)
        {
            if self.driver_interacting {
                self.reset_awareness();
                return;
            }
            self.awareness = min(
                self.awareness + ((5. - 1.25) * (1. - self.awareness) + 1.25) * self.step_change,
                1.,
            );
            if self.awareness == 1. {
                self.last_wheeltouch_awareness =
                    min(self.last_wheeltouch_awareness + self.step_change, 1.);
            }
            if self.awareness > self.threshold_alert_2 {
                return;
            }
        }
        let certainly_distracted =
            self.driver_distraction_filter > 0.63 && self.driver_distracted && self.face_detected;
        let maybe_distracted = self.is_model_uncertain || !self.face_detected;
        if (certainly_distracted || maybe_distracted)
            && !(lowspeed_exemption || always_on_exemption)
        {
            self.awareness = max(self.awareness - self.step_change, -0.1);
        }
        if self.awareness <= 0. {
            self.alert_level = AlertLevel::Three;
            if awareness_prev > 0. {
                self.alert_3_cnt += 1;
                self.cnt_since_alert_3 = 0;
            } else {
                self.cnt_since_alert_3 += 1;
            }
            if self.cnt_since_alert_3 == 100 {
                self.no_response_cnt += 1;
            }
        } else if self.awareness <= self.threshold_alert_2 {
            self.alert_level = AlertLevel::Two;
        } else if self.awareness <= self.threshold_alert_1 {
            self.alert_level = AlertLevel::One;
            if alert_level_prev == AlertLevel::None
                && self.active_policy == Policy::Vision
                && certainly_distracted
                && self.distracted_types.sleep
                && self.sleep_alert_1_cnt_cooldown == 0
            {
                self.sleep_alert_1_cnt = (self.sleep_alert_1_cnt + 1)
                    .min(crate::sleep::EXCESSIVE_SLEEP_ALERT_LOCKOUT_COUNT);
                self.sleep_alert_1_cnt_cooldown =
                    (crate::sleep::SLEEP_ALERT_1_CNT_COOLDOWN / crate::DT_DMON) as u32;
                self.too_distracted |= self.lockout_until_restart();
            }
        }
    }
}

#[cfg(test)]
mod sleep_lockout_tests {
    use crate::{sleep::EXCESSIVE_SLEEP_ALERT_LOCKOUT_COUNT, DriverMonitoring, Input};

    fn asleep() -> Input {
        let mut input = Input::default();
        input.driver.left.sleep_prob = 0.9;
        input
    }

    #[test]
    fn fifteen_sleep_alerts_lock_out_until_restart() {
        let mut dm = DriverMonitoring::new(false, false, false);
        let awake = Input::default();
        let mut alerts = 0;
        while alerts < EXCESSIVE_SLEEP_ALERT_LOCKOUT_COUNT {
            for _ in 0..200 {
                dm.run_step(&asleep()).unwrap();
            }
            // driver wakes up: awareness recovers and the 20 s count cooldown passes
            for _ in 0..800 {
                dm.run_step(&awake).unwrap();
            }
            alerts += 1;
            assert_eq!(dm.sleep_alert_1_cnt, alerts);
        }
        assert!(dm.lockout_until_restart());
        assert!(dm.too_distracted);
        for _ in 0..40000 {
            dm.run_step(&awake).unwrap();
        }
        assert!(dm.too_distracted, "the sleep lockout does not time out");
    }
}
