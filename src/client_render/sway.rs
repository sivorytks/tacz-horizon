//! Procedural first-person weapon inertia, as TaCZ does it: the game's own hand lag is undone
//! and replaced by a much smaller one, plus a dip on jumping and landing.

use super::dynamics::{SecondOrderDynamics, TACZ_SPRING_RATE_SCALE};

/// `FirstPersonRenderGunEvent.JUMPING_DYNAMICS` (`(0.28, 1.0, 0.65)`) scaled to real-time `dt`.
const JUMPING_DYNAMICS_FREQ_RT: f32 = 0.28 * TACZ_SPRING_RATE_SCALE;

/// Per-frame procedural offset and rotation applied to the first-person ViewModel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeaponSwayOutput {
    /// Model-space translation in blocks (`+x` right, `+y` up), before the view-model depth scale.
    pub translation: [f32; 3],
    /// Euler rotation in degrees (`[pitch_x, yaw_y]`).
    pub rotation_deg: [f32; 2],
    /// The hand rotation the game has already applied (`[x, y]` degrees), to be turned back.
    pub game_lag_deg: [f32; 2],
}

/// Wraps a yaw difference in degrees into `[-180.0, 180.0]`.
pub fn wrap_angle_delta_deg(delta: f32) -> f32 {
    let mut d = (delta + 180.0).rem_euclid(360.0) - 180.0;
    if !d.is_finite() {
        d = 0.0;
    }
    d
}

/// Weapon sway & inertia controller.
#[derive(Clone, Debug)]
pub struct WeaponSwayController {
    /// `[pitch, yaw]` now, and the game's lagging copy of it (`xBob`, `yBob`) for two ticks.
    rot: [f32; 2],
    bob: Option<[f32; 2]>,
    bob_o: [f32; 2],
    last_on_ground: bool,
    jump_progress: f32,
    jump_dip: SecondOrderDynamics,
}

impl Default for WeaponSwayController {
    fn default() -> Self {
        Self {
            rot: [0.0; 2],
            bob: None,
            bob_o: [0.0; 2],
            last_on_ground: true,
            jump_progress: 0.0,
            jump_dip: SecondOrderDynamics::new(JUMPING_DYNAMICS_FREQ_RT, 1.0, 0.65, 0.0),
        }
    }
}

impl WeaponSwayController {
    /// Resets jump history on world leave / gun switch / death so the weapon does not jerk.
    /// The turn lag is kept: the game does not reset its own on a slot switch.
    pub fn reset(&mut self) {
        self.last_on_ground = true;
        self.jump_progress = 0.0;
        self.jump_dip = SecondOrderDynamics::new(JUMPING_DYNAMICS_FREQ_RT, 1.0, 0.65, 0.0);
    }

    /// One client tick: follow the view exactly as the game's hand sway does.
    pub fn tick(&mut self, yaw_deg: f32, pitch_deg: f32) {
        self.rot = [pitch_deg, yaw_deg];
        let old = self.bob.unwrap_or(self.rot);
        self.bob_o = old;
        self.bob = Some([
            old[0] + (pitch_deg - old[0]) * 0.5,
            old[1] + wrap_angle_delta_deg(yaw_deg - old[1]) * 0.5,
        ]);
    }

    /// Advances the jump spring; `yaw` and `pitch` are the view this frame.
    pub fn update(
        &mut self,
        dt_s: f32,
        yaw_deg: Option<f32>,
        pitch_deg: Option<f32>,
        vertical_vel: f32,
        on_ground: bool,
    ) {
        let dt = dt_s.clamp(0.001, 0.05);
        if let (Some(y), Some(p)) = (yaw_deg, pitch_deg) {
            self.rot = [p, y];
        }

        // Jump & landing vertical impulse (mirrors TaCZ `FirstPersonRenderGunEvent.applyJumpingSway`).
        if on_ground {
            if !self.last_on_ground {
                // Match `FirstPersonRenderGunEvent.java:301-304`: `vel / -0.1f` clamped `<= 1.0`.
                self.jump_progress = (vertical_vel / -0.1).clamp(0.0, 1.0);
                self.last_on_ground = true;
            } else {
                self.jump_progress = (self.jump_progress - dt / 0.15).max(0.0);
            }
        } else if self.last_on_ground {
            // Match `FirstPersonRenderGunEvent.java:314-317`: `f / 0.42f` capped `<= 1.0` (no `-1.0` floor).
            self.jump_progress = (vertical_vel / 0.42).min(1.0);
            self.last_on_ground = false;
        } else {
            self.jump_progress = (self.jump_progress - dt / 0.30).max(0.0);
        }
        self.jump_dip.update(dt, self.jump_progress);
    }

    /// The offsets for a frame `partial` of the way through the tick.
    pub fn frame(&self, partial: f32, ads_progress: f32) -> WeaponSwayOutput {
        let bob = self.bob.unwrap_or(self.rot);
        let lerp = |i: usize| {
            self.bob_o[i] + wrap_angle_delta_deg(bob[i] - self.bob_o[i]) * partial
        };
        let (lag_x, lag_y) = if self.bob.is_some() {
            (self.rot[0] - lerp(0), wrap_angle_delta_deg(self.rot[1] - lerp(1)))
        } else {
            (0.0, 0.0)
        };
        // TaCZ: `tanh(lag / 25) * 25`, then 0.05 degrees and 0.1 / 3 texels per degree.
        let soft = |v: f32| (v / 25.0).tanh() * 25.0;
        let (x, y) = (soft(lag_x), soft(lag_y));
        let texel = 0.1 / 16.0 / 3.0;
        let hip = 1.0 - ads_progress.clamp(0.0, 1.0) * 0.96;
        // TaCZ `FirstPersonRenderGunEvent.java:329-333`: `JUMPING_DYNAMICS.update(-2.0 * p)`,
        // applied as `-f1 / 16.0` on `root.offsetY` with no ADS attenuation or `[-1, 1]` clamp.
        let jump = self.jump_dip.value() * 0.125;

        WeaponSwayOutput {
            translation: [-y * texel * hip, x * texel * hip - jump, 0.0],
            rotation_deg: [-x * 0.05 * hip, -y * 0.05 * hip],
            game_lag_deg: [lag_x * 0.1, lag_y * 0.1],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_lags_the_gun_and_settles_to_zero() {
        let mut sw = WeaponSwayController::default();
        sw.tick(0.0, 0.0);
        sw.tick(40.0, 0.0);
        let out = sw.frame(1.0, 0.0);
        assert!((out.game_lag_deg[1] - 2.0).abs() < 1e-3, "{out:?}");
        assert!(out.translation[0] < 0.0, "turning right should lag gun left: {out:?}");
        assert!(out.rotation_deg[1].abs() <= 1.25, "{out:?}");
        for _ in 0..20 {
            sw.tick(40.0, 0.0);
        }
        assert!(sw.frame(1.0, 0.0).translation[0].abs() < 1e-4);
    }

    #[test]
    fn a_fast_turn_stays_small() {
        let mut sw = WeaponSwayController::default();
        sw.tick(0.0, 0.0);
        sw.tick(179.0, 0.0);
        let out = sw.frame(0.0, 0.0);
        assert!(out.translation[0].abs() < 0.06 && out.rotation_deg[1].abs() <= 1.25, "{out:?}");
    }

    #[test]
    fn wrap_angle_handles_180_degree_boundary() {
        assert!((wrap_angle_delta_deg(359.0 - 1.0) - (-2.0)).abs() < 1e-4);
        assert!((wrap_angle_delta_deg(1.0 - 359.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn jump_dip_is_not_attenuated_in_ads_and_has_no_negative_floor() {
        let mut sw = WeaponSwayController::default();
        sw.update(0.05, Some(0.0), Some(0.0), -0.84, false);
        assert!(sw.jump_progress < -1.0, "expected unclamped negative jump_progress, got {}", sw.jump_progress);
        let hip = sw.frame(1.0, 0.0).translation[1];
        let ads = sw.frame(1.0, 1.0).translation[1];
        assert!((hip - ads).abs() < 1e-6, "jump dip must match in hip and ADS: hip={hip}, ads={ads}");
    }
}
