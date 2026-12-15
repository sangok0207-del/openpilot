use crate::lead::Lead;
use openpilot_control_policy::math::clip;

const fn times() -> [f64; 13] {
    let mut values = [0.; 13];
    let mut index = 0;
    while index <= 12 {
        let ratio = index as f64 / 12.;
        values[index] = 10. * (ratio * ratio);
        index += 1;
    }
    values
}
pub const TIMES: [f64; 13] = times();

pub fn stopped_equivalence(speed: f64) -> f64 {
    speed.powi(2) / (2. * 2.5)
}
pub fn safe_distance(speed: f64, follow: f64, brake: f64, stop: f64) -> f64 {
    speed.powi(2) / (2. * brake) + follow * speed + stop
}
// NumPy scalar **2 follows libm pow, whereas ndarray **2 uses multiplication.
// The scalar current-following display must retain that rare one-ULP distinction.
pub(super) fn scalar_desired_distance(
    speed: f64,
    lead: f64,
    follow: f64,
    brake: f64,
    stop: f64,
) -> f64 {
    speed.powf(std::hint::black_box(2.)) / (2. * brake) + follow * speed + stop
        - lead.powf(std::hint::black_box(2.)) / 5.
}

pub fn desired_distance(speed: f64, lead_speed: f64, follow: f64, brake: f64, stop: f64) -> f64 {
    safe_distance(speed, follow, brake, stop) - stopped_equivalence(lead_speed)
}

pub fn extrapolate(distance: f64, speed: f64, acceleration: f64, tau: f64) -> [[f64; 2]; 13] {
    let mut velocity_integral = 0.;
    let mut position_integral = 0.;
    let mut previous_time = 0.;
    std::array::from_fn(|i| {
        let time = TIMES[i];
        let dt = time - previous_time;
        let acceleration = acceleration * (-tau * time.powi(2) / 2.).exp();
        velocity_integral += dt * acceleration;
        let velocity = clip(speed + velocity_integral, 0., 1e8);
        position_integral += dt * velocity;
        previous_time = time;
        [distance + position_integral, velocity]
    })
}

pub fn lead(lead: &Lead, ego_speed: f64) -> ([[f64; 2]; 13], f64) {
    let (distance, speed, acceleration, tau) = if lead.status {
        (lead.d_rel, lead.v_lead, lead.a_lead_k, lead.a_lead_tau)
    } else {
        (50., ego_speed + 10., 0., 1.5)
    };
    let minimum = ((ego_speed + speed) / 2.) * (ego_speed - speed) / (4. * 2.);
    let distance = clip(distance, minimum, 1e8);
    let speed = clip(speed, 0., 1e8);
    let acceleration = clip(acceleration, -10., 5.);
    (extrapolate(distance, speed, acceleration, tau), speed)
}

// comma 1.0 (long_mpc.py) model/radar lead fusion.
const LEAD_T_IDXS: [f64; 6] = [0., 2., 4., 6., 8., 10.];
const RADAR_RESIDUAL_DECAY_T: f64 = 2.0;
const CLIP_MODEL_LEAD_ACCEL: f64 = 2.0;
const LEAD_FALLBACK_RANGE: [f64; 2] = [2.5, 3.5];
const ACCEL_MIN: f64 = -3.5;
const FUSION_MIN_MODEL_PROB: f64 = 0.5;

fn integrate(distance: f64, speed: f64, acceleration: &[f64; 13]) -> [[f64; 2]; 13] {
    let mut velocity_integral = 0.;
    let mut position_integral = 0.;
    let mut previous_time = 0.;
    std::array::from_fn(|i| {
        let time = TIMES[i];
        let dt = time - previous_time;
        velocity_integral += dt * acceleration[i];
        let velocity = clip(speed + velocity_integral, 0., 1e8);
        position_integral += dt * velocity;
        previous_time = time;
        [distance + position_integral, velocity]
    })
}

fn stopped_equivalence_with(speed: f64, brake: f64) -> f64 {
    speed.powi(2) / (2. * brake)
}

fn lerp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    for i in 1..xs.len() {
        if x <= xs[i] {
            let ratio = (x - xs[i - 1]) / (xs[i] - xs[i - 1]);
            return ys[i - 1] + ratio * (ys[i] - ys[i - 1]);
        }
    }
    ys[ys.len() - 1]
}

/// The radar lead trajectory, or, when the model sees that lead too
/// (modelProb > 0.5), the model's predicted lead acceleration anchored to the
/// radar's current acceleration. When the radar asks for hard braking it
/// smoothly falls back to whichever is more pessimistic.
pub fn fused_lead(
    radar_lead: &Lead,
    model_accel: Option<&[f64]>,
    ego_speed: f64,
    stop: f64,
) -> ([[f64; 2]; 13], f64) {
    let model_prob = if radar_lead.status {
        radar_lead.model_prob
    } else {
        0.
    };
    let model_accel = match model_accel {
        Some(values)
            if model_prob > FUSION_MIN_MODEL_PROB && values.len() >= LEAD_T_IDXS.len() =>
        {
            values
        }
        _ => return lead(radar_lead, ego_speed),
    };
    let (radar, speed) = lead(radar_lead, ego_speed);
    let distance = radar[0][0];
    let acceleration = clip(radar_lead.a_lead_k, -10., 5.);
    let tau = radar_lead.a_lead_tau;
    let model: [f64; 6] =
        std::array::from_fn(|i| clip(model_accel[i], -10., CLIP_MODEL_LEAD_ACCEL));
    let fused_accel: [f64; 13] = std::array::from_fn(|i| {
        let time = TIMES[i];
        let a_model = lerp(time, &LEAD_T_IDXS, &model);
        let a_radar = acceleration * (-tau * time.powi(2) / 2.).exp();
        let residual = (acceleration - model[0]) * (-time / RADAR_RESIDUAL_DECAY_T).exp();
        clip(a_model + residual, -10., a_radar.max(CLIP_MODEL_LEAD_ACCEL))
    });
    let fused = integrate(distance, speed, &fused_accel);
    let x_obs_radar = radar[0][0]
        + stopped_equivalence_with(radar[0][1], (-ACCEL_MIN).max(-acceleration));
    let d_hi = stop + stopped_equivalence_with(ego_speed, LEAD_FALLBACK_RANGE[0]);
    let d_lo = stop + stopped_equivalence_with(ego_speed, LEAD_FALLBACK_RANGE[1]);
    let weight = lerp(x_obs_radar, &[d_lo, d_hi + 0.5], &[1., 0.]);
    let blended = std::array::from_fn(|i| {
        let fused_comfort = fused[i][0] + stopped_equivalence(fused[i][1]);
        let radar_comfort = radar[i][0] + stopped_equivalence(radar[i][1]);
        let pessimistic = if radar_comfort < fused_comfort {
            radar[i]
        } else {
            fused[i]
        };
        [
            (1. - weight) * fused[i][0] + weight * pessimistic[0],
            (1. - weight) * fused[i][1] + weight * pessimistic[1],
        ]
    });
    (blended, speed)
}

pub(super) fn numpy_min(values: &[f64]) -> f64 {
    numpy_min_iter(values.iter().copied())
}

pub(super) fn numpy_min_iter(values: impl Iterator<Item = f64>) -> f64 {
    values
        .reduce(|left, right| {
            if left.is_nan() || right.is_nan() {
                f64::NAN
            } else if left < right {
                left
            } else {
                right
            }
        })
        .unwrap_or(f64::INFINITY)
}

pub(super) fn numpy_max_zero(value: f64) -> f64 {
    if value.is_nan() {
        value
    } else {
        value.max(0.)
    }
}

pub(super) fn argmin(values: &[f64]) -> usize {
    let mut index = 0;
    for i in 1..values.len() {
        if values[index].is_nan() {
            break;
        }
        if values[i].is_nan() || values[i] < values[index] {
            index = i;
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::{fused_lead, lead};
    use crate::lead::Lead;

    fn radar_lead(distance: f64, speed: f64, accel: f64, model_prob: f64) -> Lead {
        Lead {
            status: true,
            d_rel: distance,
            v_lead: speed,
            a_lead_k: accel,
            a_lead_tau: 1.5,
            model_prob,
            ..Lead::default()
        }
    }

    #[test]
    fn without_a_confident_model_lead_the_radar_trajectory_is_unchanged() {
        let ego = 20.;
        let radar = radar_lead(40., 18., 0.5, 0.3);
        let model = [-2.; 6];
        assert_eq!(fused_lead(&radar, Some(&model), ego, 6.), lead(&radar, ego));
        let seen = radar_lead(40., 18., 0.5, 0.9);
        assert_eq!(fused_lead(&seen, None, ego, 6.), lead(&seen, ego));
    }

    #[test]
    fn a_model_predicting_the_lead_slowing_shortens_its_future_distance() {
        // far lead (no fallback): the model's braking prediction shows up later on
        let ego = 20.;
        let radar = radar_lead(60., 20., 0., 0.9);
        let (base, _) = lead(&radar, ego);
        let (fused, _) = fused_lead(&radar, Some(&[0., -1.5, -1.5, -1.5, -1.5, -1.5]), ego, 6.);
        assert_eq!(fused[0], base[0]);
        assert!(fused[12][0] < base[12][0] - 10.);
        assert!(fused[12][1] < base[12][1]);
    }

    #[test]
    fn a_close_hard_braking_radar_lead_falls_back_to_the_pessimistic_radar_plan() {
        // 8 m ahead, braking hard: the model's optimistic acceleration is ignored
        let ego = 15.;
        let radar = radar_lead(8., 10., -4., 0.9);
        let (base, _) = lead(&radar, ego);
        let (fused, _) = fused_lead(&radar, Some(&[2.; 6]), ego, 6.);
        let comfort = |row: [f64; 2]| row[0] + super::stopped_equivalence(row[1]);
        for i in 0..13 {
            assert!(comfort(fused[i]) <= comfort(base[i]) + 1e-9);
        }
    }
    #[test]
    fn streamed_margins_keep_nan_and_signed_zero_semantics() {
        use super::numpy_min_iter;

        assert_eq!(numpy_min_iter(std::iter::empty()), f64::INFINITY);
        assert_eq!(numpy_min_iter([3., -2., 4.].into_iter()), -2.);
        assert!(numpy_min_iter([4., f64::NAN, 3.].into_iter()).is_nan());
        let zero = numpy_min_iter([0., -0.].into_iter());
        assert_eq!(zero.to_bits(), (-0.0_f64).to_bits());
    }

    #[test]
    fn scalar_following_distance_retains_numpy_power_rounding() {
        // Exact source comfort replay frame129: scalar **2 differs from the
        // array multiplication kernel by one ULP before distance cancellation.
        let value = super::scalar_desired_distance(
            20.0382695559549,
            30.0382695559549,
            1.3649999999999989,
            2.4,
            5.5,
        );
        assert_eq!(value.to_bits(), (-63.95473822329862_f64).to_bits());
    }
}
