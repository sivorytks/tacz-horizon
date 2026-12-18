//! Procedural first-person weapon inertia (mouse turn lag, strafe roll, jump/landing dip,
//! and subtle breathing sway), damped smoothly while aiming down sights (ADS).

use super::dynamics::SecondOrderDynamics;

/// Per-frame procedural offset and rotation applied to the first-person ViewModel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeaponSwayOutput {
    /// View-space translation in blocks (`+x` right, `+y` up, `+z` back).
    pub translation: [f32; 3],
    /// Euler rotation in degrees (`[pitch_x, yaw_y, roll_z]`).
    pub rotation_deg: [f32; 3],
}

/// Wraps a yaw difference in degrees into `[-180.0, 180.0]`.
pub fn wrap_angle_delta_deg(delta: f32) -> f32 {
    let mut d = (delta + 180.0).rem_euclid(360.0) - 180.0;
    if !d.is_finite() {
        d = 0.0;
    }
    d
}

/// Spring-driven weapon sway & inertia controller.
#[derive(Clone, Debug)]
pub struct WeaponSwayController {
    last_yaw_deg: Option<f32>,
    last_pitch_deg: Option<f32>,
    unwrapped_yaw: f32,
    unwrapped_pitch: f32,
    last_on_ground: bool,
    jump_progress: f32,
    yaw_follow: SecondOrderDynamics,
    pitch_follow: SecondOrderDynamics,
    strafe_roll: SecondOrderDynamics,
    jump_dip: SecondOrderDynamics,
    current: WeaponSwayOutput,
}

impl Default for WeaponSwayController {
    fn default() -> Self {
        Self {
            last_yaw_deg: None,
            last_pitch_deg: None,
            unwrapped_yaw: 0.0,
            unwrapped_pitch: 0.0,
            last_on_ground: true,
            jump_progress: 0.0,
            yaw_follow: SecondOrderDynamics::new(3.2, 0.85, 0.0, 0.0),
            pitch_follow: SecondOrderDynamics::new(3.2, 0.85, 0.0, 0.0),
            strafe_roll: SecondOrderDynamics::new(2.6, 0.9, 0.0, 0.0),
            jump_dip: SecondOrderDynamics::new(3.2, 0.75, 0.0, 0.0),
            current: WeaponSwayOutput::default(),
        }
    }
}

impl WeaponSwayController {
    /// Resets history on world leave / gun switch / death so the weapon does not jerk.
    pub fn reset(&mut self) {
        self.last_yaw_deg = None;
        self.last_pitch_deg = None;
        self.unwrapped_yaw = 0.0;
        self.unwrapped_pitch = 0.0;
        self.last_on_ground = true;
        self.jump_progress = 0.0;
        self.yaw_follow = SecondOrderDynamics::new(3.2, 0.85, 0.0, 0.0);
        self.pitch_follow = SecondOrderDynamics::new(3.2, 0.85, 0.0, 0.0);
        self.strafe_roll = SecondOrderDynamics::new(2.6, 0.9, 0.0, 0.0);
        self.jump_dip = SecondOrderDynamics::new(3.2, 0.75, 0.0, 0.0);
        self.current = WeaponSwayOutput::default();
    }

    /// Advances procedural sway from player look angles, strafe input (`-1..=1`), vertical motion,
    /// and ADS progress (`0..=1`).
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        dt_s: f32,
        yaw_deg: Option<f32>,
        pitch_deg: Option<f32>,
        strafe_input: f32,
        vertical_vel: f32,
        on_ground: bool,
        elapsed_s: f32,
        ads_progress: f32,
    ) -> WeaponSwayOutput {
        let dt = dt_s.clamp(0.001, 0.05);
        if let (Some(y), Some(p)) = (yaw_deg, pitch_deg) {
            if let (Some(prev_y), Some(prev_p)) = (self.last_yaw_deg, self.last_pitch_deg) {
                self.unwrapped_yaw += wrap_angle_delta_deg(y - prev_y);
                self.unwrapped_pitch += (p - prev_p).clamp(-45.0, 45.0);
            }
            self.last_yaw_deg = Some(y);
            self.last_pitch_deg = Some(p);
        }

        // Jump & landing vertical impulse (mirrors TaCZ `FirstPersonRenderGunEvent.applyJumpingSway`).
        if on_ground {
            if !self.last_on_ground {
                self.jump_progress = (-vertical_vel / 0.25).clamp(0.2, 1.0);
                self.last_on_ground = true;
            } else {
                self.jump_progress = (self.jump_progress - dt / 0.15).max(0.0);
            }
        } else if self.last_on_ground {
            self.jump_progress = (vertical_vel / 0.42).clamp(-1.0, 1.0);
            self.last_on_ground = false;
        } else {
            self.jump_progress = (self.jump_progress - dt / 0.30).max(0.0);
        }

        let smooth_yaw = self.yaw_follow.update(dt, self.unwrapped_yaw);
        let smooth_pitch = self.pitch_follow.update(dt, self.unwrapped_pitch);
        let yaw_s = (self.unwrapped_yaw - smooth_yaw).clamp(-18.0, 18.0);
        let pitch_s = (self.unwrapped_pitch - smooth_pitch).clamp(-14.0, 14.0);
        let strafe_s = self.strafe_roll.update(dt, strafe_input.clamp(-1.0, 1.0));
        let jump_s = self.jump_dip.update(dt, self.jump_progress);

        let ads = ads_progress.clamp(0.0, 1.0);
        let hip = 1.0 - ads * 0.88;

        // Breathing idle sway (very subtle in hipfire, nearly gone in ADS).
        let breath_x = (elapsed_s * 1.3).sin() * 0.0025 * hip;
        let breath_y = (elapsed_s * 2.1 + 0.7).sin() * 0.0022 * hip;

        // Turning right (+yaw_s) lags weapon left (-x) and rolls/yaws behind the turn.
        // Looking down (+pitch_s) lags weapon up (+y) and pitches slightly upward.
        let tx = (-yaw_s * 0.0038 - strafe_s * 0.022) * hip + breath_x;
        let ty = (pitch_s * 0.0032 - jump_s * 0.035) * hip + breath_y;
        let tz = (yaw_s.abs() * 0.0007 + strafe_s.abs() * 0.006) * hip;

        let rot_pitch = (pitch_s * 0.36 - jump_s * 2.4) * hip;
        let rot_yaw = (-yaw_s * 0.42) * hip;
        let rot_roll = (-yaw_s * 0.35 - strafe_s * 3.8) * hip;

        self.current = WeaponSwayOutput {
            translation: [tx.clamp(-0.08, 0.08), ty.clamp(-0.08, 0.08), tz.clamp(-0.04, 0.04)],
            rotation_deg: [
                rot_pitch.clamp(-8.0, 8.0),
                rot_yaw.clamp(-10.0, 10.0),
                rot_roll.clamp(-10.0, 10.0),
            ],
        };
        self.current
    }

    pub fn current(&self) -> WeaponSwayOutput {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_turn_creates_inertial_lag_and_settles_to_zero() {
        let mut sw = WeaponSwayController::default();
        sw.update(0.016, Some(0.0), Some(0.0), 0.0, 0.0, true, 0.0, 0.0);
        // Turn right (+10 deg yaw)
        let out = sw.update(0.016, Some(10.0), Some(0.0), 0.0, 0.0, true, 0.016, 0.0);
        assert!(out.translation[0] < -0.002, "turning right should lag gun left: {out:?}");
        assert!(out.rotation_deg[1] < -0.1, "turning right should yaw-lag gun: {out:?}");

        // Hold steady: inertia settles back toward 0.
        let mut last = out;
        for i in 0..80 {
            last = sw.update(0.016, Some(10.0), Some(0.0), 0.0, 0.0, true, (i + 2) as f32 * 0.016, 0.0);
        }
        assert!(last.translation[0].abs() < 0.004);
        assert!(last.rotation_deg[1].abs() < 0.1);
    }

    #[test]
    fn ads_strongly_dampens_strafe_and_turn_sway() {
        let mut hip = WeaponSwayController::default();
        let mut ads = WeaponSwayController::default();
        for i in 0..15 {
            hip.update(0.016, Some(i as f32 * 2.0), Some(0.0), 1.0, 0.0, true, i as f32 * 0.016, 0.0);
            ads.update(0.016, Some(i as f32 * 2.0), Some(0.0), 1.0, 0.0, true, i as f32 * 0.016, 1.0);
        }
        assert!(ads.current().rotation_deg[2].abs() < hip.current().rotation_deg[2].abs() * 0.2);
    }

    #[test]
    fn wrap_angle_handles_180_degree_boundary() {
        assert!((wrap_angle_delta_deg(359.0 - 1.0) - (-2.0)).abs() < 1e-4);
        assert!((wrap_angle_delta_deg(1.0 - 359.0) - 2.0).abs() < 1e-4);
    }
}
