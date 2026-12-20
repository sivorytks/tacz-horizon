//! Second-order dynamics spring-damper for smooth ADS / sway transitions and 1D Perlin noise.

use std::f32::consts::PI;

/// Ratio matching TaCZ's `SecondOrderDynamics.java` background thread
/// (`f = 0.05` stepped every `6 ms` = `25/3 ≈ 8.333×` real-time `dt`).
pub const TACZ_SPRING_RATE_SCALE: f32 = 50.0 / 6.0;

/// Second-order spring-damper system (`f` frequency Hz, `z` damping ratio, `r` initial response).
#[derive(Clone, Copy, Debug)]
pub struct SecondOrderDynamics {
    xp: f32,
    y: f32,
    yd: f32,
    k1: f32,
    k2: f32,
    k3: f32,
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
        }
    }

    pub fn value(&self) -> f32 {
        self.y
    }

    pub fn snap_to(&mut self, target: f32) {
        self.xp = target;
        self.y = target;
        self.yd = 0.0;
    }

    pub fn update(&mut self, dt: f32, x: f32) -> f32 {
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
}
