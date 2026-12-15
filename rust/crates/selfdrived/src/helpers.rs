use openpilot_calibrationd::orientation::{compose, rotation};
use openpilot_locationd::orientation::{apply, rotate_std, Matrix, IDENTITY};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Measurement {
    pub xyz: [f64; 3],
    pub xyz_std: [f64; 3],
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Pose {
    pub orientation: Measurement,
    pub velocity: Measurement,
    pub acceleration: Measurement,
    pub angular_velocity: Measurement,
}

#[derive(Serialize)]
pub struct PoseCalibrator {
    pub calibrated: bool,
    rpy: [f64; 3],
    calib_from_device: Matrix,
}

impl Default for PoseCalibrator {
    fn default() -> Self {
        Self {
            calibrated: false,
            rpy: [0.0; 3],
            calib_from_device: IDENTITY,
        }
    }
}

impl PoseCalibrator {
    pub fn feed(&mut self, rpy: [f64; 3], calibrated: bool) {
        self.rpy = rpy;
        let matrix = rotation(rpy);
        self.calib_from_device = std::array::from_fn(|i| std::array::from_fn(|j| matrix[j][i]));
        self.calibrated = calibrated;
    }

    fn transform(&self, input: &Measurement) -> Measurement {
        Measurement {
            xyz: apply(self.calib_from_device, input.xyz),
            xyz_std: rotate_std(self.calib_from_device, input.xyz_std),
        }
    }

    pub fn build(&self, input: &Pose) -> Pose {
        Pose {
            orientation: Measurement {
                xyz: compose(input.orientation.xyz, self.rpy),
                xyz_std: [f64::NAN; 3],
            },
            velocity: self.transform(&input.velocity),
            acceleration: self.transform(&input.acceleration),
            angular_velocity: self.transform(&input.angular_velocity),
        }
    }
}

#[derive(Default, Deserialize)]
pub struct ActuationInput {
    pub longitudinal_active: bool,
    pub lateral_active: bool,
    pub steering_pressed: bool,
    pub ego_acceleration: f64,
    pub ego_speed: f64,
    pub roll: f64,
    /// controlsState.curvature: the steering angle must agree with the yaw rate.
    pub curvature: f64,
    /// liveParameters.valid: roll and angle offset are trusted.
    pub parameters_valid: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExcessiveActuation {
    Longitudinal,
    Lateral,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("math domain error")]
    InfiniteRoll,
}

#[derive(Default, Serialize)]
pub struct ExcessiveActuationCheck {
    excessive_counter: u64,
    long_engaged_counter: u64,
    engaged_counter: u64,
}

impl ExcessiveActuationCheck {
    pub fn update(
        &mut self,
        input: &ActuationInput,
        pose: &Pose,
    ) -> Result<Option<ExcessiveActuation>, Error> {
        let acceleration = pose.acceleration.xyz[0];
        let excessive_acceleration = acceleration > 2.5 * 2.0;
        let excessive_deceleration = acceleration < -4.0 * 2.0;
        // comma 1.0: give a fresh engagement 1 s before judging, like lateral.
        self.long_engaged_counter = if input.longitudinal_active {
            self.long_engaged_counter + 1
        } else {
            0
        };
        let longitudinal = self.long_engaged_counter > 100
            && (excessive_acceleration || excessive_deceleration);
        if input.roll.is_infinite() {
            return Err(Error::InfiniteRoll);
        }
        let lateral_acceleration =
            input.ego_speed * pose.angular_velocity.xyz[2] - input.roll.sin() * 9.81;
        // comma 1.0: a loose mount can fake a yaw rate, so the steering angle
        // must agree; both need a valid roll and angle offset.
        let steering_lateral_acceleration =
            input.ego_speed.powi(2) * input.curvature - input.roll.sin() * 9.81;
        let steering_agrees = lateral_acceleration * steering_lateral_acceleration > 0.
            && steering_lateral_acceleration.abs() > 3.0;
        self.engaged_counter = if input.lateral_active
            && !input.steering_pressed
            && input.parameters_valid
        {
            self.engaged_counter + 1
        } else {
            0
        };
        let lateral = self.engaged_counter > 100
            && lateral_acceleration.abs() > 3.0 * 2.0
            && steering_agrees;
        let valid = (input.ego_acceleration - acceleration).abs() < 2.0;
        self.excessive_counter = if valid && (longitudinal || lateral) {
            self.excessive_counter + 1
        } else {
            0
        };
        Ok(if self.excessive_counter > 25 {
            Some(if longitudinal {
                ExcessiveActuation::Longitudinal
            } else {
                ExcessiveActuation::Lateral
            })
        } else {
            None
        })
    }
}

pub fn camera_packets(
    use_wide_camera: bool,
    _disable_dm: i32,
    _simulation: bool,
) -> Vec<&'static str> {
    let mut packets = vec!["roadCameraState"];
    // Driver camera/model health belongs to the always-running DM2 fallback.
    if use_wide_camera {
        packets.push("wideRoadCameraState");
    }
    packets
}

#[cfg(test)]
mod excessive_actuation_tests {
    use super::*;

    fn yawing(rate: f64) -> Pose {
        let mut pose = Pose::default();
        pose.angular_velocity.xyz[2] = rate;
        pose
    }

    fn run(check: &mut ExcessiveActuationCheck, input: &ActuationInput, pose: &Pose) -> bool {
        (0..200).any(|_| check.update(input, pose).unwrap().is_some())
    }

    #[test]
    fn lateral_needs_the_steering_angle_to_agree_and_valid_parameters() {
        // 20 m/s with 0.4 rad/s yaw: 8 m/s^2, beyond 2x ISO
        let mut input = ActuationInput {
            lateral_active: true,
            ego_speed: 20.,
            curvature: 0.02, // 8 m/s^2 the same way
            parameters_valid: true,
            ..ActuationInput::default()
        };
        assert!(run(&mut ExcessiveActuationCheck::default(), &input, &yawing(0.4)));
        input.curvature = 0.; // a loose mount: the wheel is straight
        assert!(!run(&mut ExcessiveActuationCheck::default(), &input, &yawing(0.4)));
        input.curvature = 0.02;
        input.parameters_valid = false;
        assert!(!run(&mut ExcessiveActuationCheck::default(), &input, &yawing(0.4)));
    }

    #[test]
    fn longitudinal_waits_a_second_after_engaging() {
        let input = ActuationInput {
            longitudinal_active: true,
            ego_acceleration: -9.,
            ..ActuationInput::default()
        };
        let mut pose = Pose::default();
        pose.acceleration.xyz[0] = -9.;
        let mut check = ExcessiveActuationCheck::default();
        let first = (1..=200)
            .find(|_| check.update(&input, &pose).unwrap().is_some())
            .unwrap();
        assert_eq!(first, 100 + 26, "1 s buffer, then 0.25 s of excess");
    }
}
