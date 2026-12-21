//! Second-order dynamics spring-damper for smooth ADS / sway transitions and 1D Perlin noise.

use std::f32::consts::PI;

/// Ratio matching TaCZ's `SecondOrderDynamics.java` background thread
/// (`f = 0.05` stepped every `6 ms` = `25/3 ≈ 8.333×` real-time `dt`).
pub const TACZ_SPRING_RATE_SCALE: f32 = 50.0 / 6.0;
/// Fixed step (`0.05`) used by `SecondOrderDynamics.java:60`.
pub const TACZ_DISCRETE_DT: f32 = 0.05;
/// Real-time sleep interval (`6 ms`) used by `SecondOrderDynamics.java:70`.
pub const TACZ_DISCRETE_INTERVAL_S: f32 = 0.006;

/// Second-order spring-damper system (`f` frequency Hz, `z` damping ratio, `r` initial response).
#[derive(Clone, Copy, Debug)]
pub struct SecondOrderDynamics {
    xp: f32,
    y: f32,
    yd: f32,
    k1: f32,
    k2: f32,
    k3: f32,
    discrete: bool,
    accum_s: f32,
}

impl SecondOrderDynamics {
    pub fn new(f: f32, z: f32, r: f32, x0: f32) -> Self {
        let f = f.max(0.01);
        let pi_f = PI * f;
        let k1 = z / pi_f;
        let k2 = 1.0 / ((2.0 * pi_f) * (2.0 * pi_f));
        let k3 = r * z / (2.0 * pi_f);
        Self {
            xp: x0,
            y: x0,
            yd: 0.0,
            k1,
            k2,
            k3,
            discrete: false,
            accum_s: 0.0,
        }
    }

    /// Creates a discrete spring matching `SecondOrderDynamics.java:49-75` (`f = 0.05` stepped
    /// every `6 ms` without `k2_stable`, using raw JAR `(f, z, r)` parameters).
    pub fn new_tacz_discrete(f: f32, z: f32, r: f32, x0: f32) -> Self {
        let mut s = Self::new(f, z, r, x0);
        s.discrete = true;
        s
    }

    pub fn value(&self) -> f32 {
        self.y
    }

    pub fn snap_to(&mut self, target: f32) {
        self.xp = target;
        self.y = target;
        self.yd = 0.0;
        self.accum_s = 0.0;
    }

    /// Performs one exact `SecondOrderDynamics.java:53-66` discrete step (`dt = 0.05`).
    pub fn step_tacz_6ms(&mut self, target: f32) -> f32 {
        if self.y.is_nan() {
            self.y = 0.0;
        }
        if self.yd.is_nan() {
            self.yd = 0.0;
        }
        let f = TACZ_DISCRETE_DT;
        let xd = (target - self.xp) / f;
        let y_next = self.y + f * self.yd;
        let k2 = if self.k2.abs() < 1e-6 { 1e-6 } else { self.k2 };
        self.yd += f * (self.xp + self.k3 * xd - self.y - self.k1 * self.yd) / k2;
        self.xp = target;
        self.y = y_next;
        self.y
    }

    pub fn update(&mut self, dt: f32, x: f32) -> f32 {
        if self.discrete {
            self.accum_s = (self.accum_s + dt.clamp(0.0, 0.1)).min(0.1);
            let mut steps = 0usize;
            while self.accum_s >= TACZ_DISCRETE_INTERVAL_S && steps < 20 {
                self.accum_s -= TACZ_DISCRETE_INTERVAL_S;
                self.step_tacz_6ms(x);
                steps += 1;
            }
            if steps == 0 {
                // Match `SecondOrderDynamics.get()` (`py + 0.05 * pyd`) between 6ms ticks.
                if self.y.is_nan() {
                    self.y = 0.0;
                }
                if self.yd.is_nan() {
                    self.yd = 0.0;
                }
                return self.y + TACZ_DISCRETE_DT * self.yd;
            }
            return self.y;
        }
        // Match `SecondOrderDynamics.java:35-41`: guard NaN state before stepping.
        if self.y.is_nan() {
            self.y = 0.0;
        }
        if self.yd.is_nan() {
            self.yd = 0.0;
        }
        let dt = dt.clamp(0.0001, 0.1);
        let xd = (x - self.xp) / dt;
        self.xp = x;
        let k2_stable = self.k2.max(dt * dt / 2.0 + dt * self.k1 / 2.0).max(dt * self.k1);
        self.y += dt * self.yd;
        self.yd += dt * (x + self.k3 * xd - self.y - self.k1 * self.yd) / k2_stable;
        self.y
    }
}

/// Lightweight deterministic 1D smooth noise for subtle idle breathing sway.
pub fn smooth_noise_1d(t: f32) -> f32 {
    let i = t.floor();
    let f = t - i;
    let u = f * f * (3.0 - 2.0 * f);
    let h0 = ((i * 127.1).sin() * 43758.5453).fract() * 2.0 - 1.0;
    let h1 = (((i + 1.0) * 127.1).sin() * 43758.5453).fract() * 2.0 - 1.0;
    h0 + (h1 - h0) * u
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_order_dynamics_converges_to_target() {
        let mut dyn_val = SecondOrderDynamics::new(4.0, 0.85, 0.0, 0.0);
        for _ in 0..120 {
            dyn_val.update(1.0 / 60.0, 1.0);
        }
        assert!((dyn_val.value() - 1.0).abs() < 0.02);
    }

    #[test]
    fn discrete_6ms_dynamics_matches_tacz_java_params() {
        let mut ads = SecondOrderDynamics::new_tacz_discrete(1.2, 1.2, 0.5, 0.0);
        for _ in 0..40 {
            ads.update(1.0 / 60.0, 1.0);
        }
        assert!((ads.value() - 1.0).abs() < 0.01, "ads={}", ads.value());
        assert!(ads.value().is_finite());

        let mut fov = SecondOrderDynamics::new_tacz_discrete(0.5, 1.2, 0.5, 70.0);
        for _ in 0..80 {
            fov.update(1.0 / 60.0, 35.0);
        }
        assert!((fov.value() - 35.0).abs() < 0.05, "fov={}", fov.value());
    }
}
