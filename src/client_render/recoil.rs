//! Gun recoil spline evaluation (`GunRecoil` pitch/yaw keyframes) and camera/visual kickback,
//! matching TaCZ `GunRecoil.getSplineFunction` + `CameraSetupEvent.applyCameraRecoil`.

use crate::gunpack::gun_data::{GunData, RecoilKeyFrame};

use super::camera::ease_in_expo;

/// TaCZ `PerlinNoise.java` 1D smoothstep-interpolated noise generator for shoot sway & Y-rotation.
#[derive(Clone, Copy, Debug)]
pub struct PerlinNoise {
    range_down: f32,
    range_up: f32,
    period_ms: i64,
    prev_num: f32,
    num: f32,
    prev_time_ms: i64,
    rng_state: u64,
}

impl PerlinNoise {
    pub fn new(range_down: f32, range_up: f32, period_ms: i64, seed: u64) -> Self {
        let mut s = Self {
            range_down,
            range_up,
            period_ms: period_ms.max(1),
            prev_num: 0.0,
            num: 0.0,
            prev_time_ms: 0,
            rng_state: seed.max(1),
        };
        s.prev_num = s.next_sample();
        s.num = s.next_sample();
        s
    }

    fn next_sample(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        let u = ((x >> 40) as f32) / ((1u64 << 24) as f32);
        u * (self.range_up - self.range_down) + self.range_down
    }

    pub fn value_at(&mut self, now_ms: i64) -> f32 {
        if now_ms < self.prev_time_ms {
            self.prev_time_ms = now_ms;
            self.prev_num = self.num;
            self.num = self.next_sample();
        }
        let elapsed = now_ms - self.prev_time_ms;
        let periods = elapsed / self.period_ms;
        let rem = elapsed % self.period_ms;
        self.prev_time_ms += periods * self.period_ms;
        let x = rem as f64 / self.period_ms as f64;
        let d0 = 3.0 * x * x - 2.0 * x * x * x;
        if periods == 1 {
            self.prev_num = self.num;
            self.num = self.next_sample();
        } else if periods > 1 {
            self.prev_num = self.next_sample();
            self.num = self.next_sample();
        }
        (self.prev_num as f64 * (1.0 - d0) + self.num as f64 * d0) as f32
    }
}

/// `FirstPersonRenderGunEvent.SHOOT_ANIMATION_TIME = 0.3f` (300 ms).
pub const SHOOT_SWAY_DURATION_MS: f32 = 300.0;
/// `FirstPersonRenderGunEvent.SHOOT_Y_SWAY = -0.1f` -> `+0.1 / 16 = +0.00625` blocks.
pub const SHOOT_Y_SWAY_BLOCKS: f32 = 0.00625;

/// `FirstPersonRenderGunEvent.java:283` uses `Easing.easeOutCubic(x)` (`1 - (1 - x)^3`).
#[inline]
pub fn ease_out_cubic_shoot(x: f32) -> f32 {
    let u = 1.0 - x.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// TaCZ shifts all JSON recoil keyframes by +30 ms (`+0.03s`) after prepending `(0.0, 0.0)`.
const RECOIL_LEAD_IN_S: f32 = 0.03;

/// One polynomial piece `a + b*dt + c*dt^2 + d*dt^3` over `[t0, t1]` (`dt = t - t0`).
#[derive(Clone, Copy, Debug, Default)]
struct CubicSegment {
    t0: f32,
    a: f32,
    b: f32,
    c: f32,
    d: f32,
}

/// Precomputed non-uniform natural cubic spline (1:1 with Apache Commons Math
/// `SplineInterpolator` used by TaCZ `GunRecoil.getSplineFunction`).
#[derive(Clone, Debug, Default)]
struct NaturalCubicSpline {
    segments: Vec<CubicSegment>,
    end_time: f32,
    end_value: f32,
}

impl NaturalCubicSpline {
    fn from_points(raw_pts: &[(f32, f32)]) -> Self {
        if raw_pts.is_empty() {
            return Self::default();
        }
        let mut sorted = raw_pts.to_vec();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Deduplicate near-identical timestamps so every interval has h_i > 0.
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(sorted.len());
        for (t, v) in sorted {
            if let Some(last) = pts.last_mut()
                && t <= last.0 + 1e-5
            {
                last.1 = v;
                continue;
            }
            pts.push((t, v));
        }

        match pts.len() {
            0 => Self::default(),
            1 => {
                let (t0, v0) = pts[0];
                Self {
                    segments: vec![CubicSegment {
                        t0,
                        a: v0,
                        b: 0.0,
                        c: 0.0,
                        d: 0.0,
                    }],
                    end_time: t0,
                    end_value: v0,
                }
            }
            2 => {
                let (t0, y0) = pts[0];
                let (t1, y1) = pts[1];
                let h = (t1 - t0).max(1e-5);
                Self {
                    segments: vec![CubicSegment {
                        t0,
                        a: y0,
                        b: (y1 - y0) / h,
                        c: 0.0,
                        d: 0.0,
                    }],
                    end_time: t1,
                    end_value: y1,
                }
            }
            len => {
                let n = len - 1;
                let mut h = Vec::with_capacity(n);
                for i in 0..n {
                    h.push((pts[i + 1].0 - pts[i].0) as f64);
                }

                // Tridiagonal Thomas solve for natural cubic spline (c[0] = c[n] = 0).
                let mut mu = vec![0.0f64; n + 1];
                let mut z = vec![0.0f64; n + 1];
                for i in 1..n {
                    let h_prev = h[i - 1];
                    let h_curr = h[i];
                    let g = 2.0 * (h_prev + h_curr) - h_prev * mu[i - 1];
                    mu[i] = h_curr / g;
                    let rhs = 3.0
                        * ((pts[i + 1].1 as f64 - pts[i].1 as f64) / h_curr
                            - (pts[i].1 as f64 - pts[i - 1].1 as f64) / h_prev);
                    z[i] = (rhs - h_prev * z[i - 1]) / g;
                }

                let mut c = vec![0.0f64; n + 1];
                let mut segments = vec![CubicSegment::default(); n];
                for j in (0..n).rev() {
                    c[j] = z[j] - mu[j] * c[j + 1];
                    let b = (pts[j + 1].1 as f64 - pts[j].1 as f64) / h[j]
                        - h[j] * (c[j + 1] + 2.0 * c[j]) / 3.0;
                    let d = (c[j + 1] - c[j]) / (3.0 * h[j]);
                    segments[j] = CubicSegment {
                        t0: pts[j].0,
                        a: pts[j].1,
                        b: b as f32,
                        c: c[j] as f32,
                        d: d as f32,
                    };
                }

                Self {
                    segments,
                    end_time: pts[n].0,
                    end_value: pts[n].1,
                }
            }
        }
    }

    fn eval(&self, t: f32) -> f32 {
        if self.segments.is_empty() {
            return 0.0;
        }
        if t <= self.segments[0].t0 {
            return self.segments[0].a;
        }
        if t >= self.end_time {
            return self.end_value;
        }
        let idx = self
            .segments
            .partition_point(|s| s.t0 <= t)
            .saturating_sub(1);
        let s = &self.segments[idx];
        let dt = t - s.t0;
        s.a + dt * (s.b + dt * (s.c + dt * s.d))
    }

    fn duration(&self) -> f32 {
        self.end_time
    }
}

#[derive(Clone, Debug)]
struct ActiveRecoilCurve {
    pitch: NaturalCubicSpline,
    yaw: NaturalCubicSpline,
    elapsed_s: f32,
    duration_s: f32,
    prev_pitch: f32,
    prev_yaw: f32,
}

/// Manages the active recoil spline, visual gun kickback, real aim-moving tick deltas,
/// and smooth sub-tick visual camera interpolation.
#[derive(Clone, Debug)]
pub struct RecoilController {
    active: Option<ActiveRecoilCurve>,
    pending_tick_dp: f32,
    pending_tick_dy: f32,
    pub visual_kick: f32,
    pub visual_pitch: f32,
    /// Current camera pitch recoil offset in degrees (negative = kicks camera upward).
    pub current_pitch_offset: f32,
    /// Current camera yaw recoil offset in degrees.
    pub current_yaw_offset: f32,
    /// Elapsed ms since last shot for TaCZ `FirstPersonRenderGunEvent.applyShootSwayAndRotation`.
    shoot_sway_elapsed_ms: f32,
    shoot_x_noise: PerlinNoise,
    shoot_y_rot_noise: PerlinNoise,
    shoot_noise_clock_ms: i64,
    rng_state: u64,
}

impl Default for RecoilController {
    fn default() -> Self {
        Self {
            active: None,
            pending_tick_dp: 0.0,
            pending_tick_dy: 0.0,
            visual_kick: 0.0,
            visual_pitch: 0.0,
            current_pitch_offset: 0.0,
            current_yaw_offset: 0.0,
            shoot_sway_elapsed_ms: SHOOT_SWAY_DURATION_MS + 1.0,
            shoot_x_noise: PerlinNoise::new(-0.2, 0.2, 400, 0xA24B_AED4_963E_E407),
            shoot_y_rot_noise: PerlinNoise::new(-0.0136, 0.0136, 100, 0x9FB2_1C65_1E98_DF25),
            shoot_noise_clock_ms: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl RecoilController {
    /// Deterministic fast PRNG in `[0.0, 1.0)` for sampling `[value[0], value[1]]` recoil ranges.
    fn next_unit(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 40) as f32) / ((1u64 << 24) as f32)
    }

    fn sample_spline(&mut self, raw: &[RecoilKeyFrame], mult: f32) -> NaturalCubicSpline {
        if raw.is_empty() {
            return NaturalCubicSpline::default();
        }
        let mut pts = Vec::with_capacity(raw.len() + 1);
        pts.push((0.0, 0.0));
        for k in raw {
            let lo = k.value[0];
            let hi = k.value[1];
            let r = self.next_unit();
            let v = (lo + (hi - lo) * r) * mult;
            pts.push((k.time.max(0.0) + RECOIL_LEAD_IN_S, v));
        }
        NaturalCubicSpline::from_points(&pts)
    }

    /// Clears the active recoil curve, pending tick deltas, and visual kickback (on weapon switch or death).
    pub fn reset(&mut self) {
        self.active = None;
        self.pending_tick_dp = 0.0;
        self.pending_tick_dy = 0.0;
        self.visual_kick = 0.0;
        self.visual_pitch = 0.0;
        self.current_pitch_offset = 0.0;
        self.current_yaw_offset = 0.0;
        self.shoot_sway_elapsed_ms = SHOOT_SWAY_DURATION_MS + 1.0;
    }

    /// Computes TaCZ `FirstPersonRenderGunEvent.applyShootSwayAndRotation` offsets:
    /// `([offset_x_blocks, offset_y_blocks], yaw_deg)` using 300 ms `easeOutCubic` + Perlin noise.
    pub fn shoot_sway_offset(&mut self, aiming_progress: f32) -> ([f32; 2], f32) {
        if self.shoot_sway_elapsed_ms >= SHOOT_SWAY_DURATION_MS {
            return ([0.0, 0.0], 0.0);
        }
        let ads = aiming_progress.clamp(0.0, 1.0);
        let raw_f = (1.0 - self.shoot_sway_elapsed_ms / SHOOT_SWAY_DURATION_MS).clamp(0.0, 1.0);
        let f = ease_out_cubic_shoot(raw_f);
        let nx = self.shoot_x_noise.value_at(self.shoot_noise_clock_ms);
        let ny_rad = self.shoot_y_rot_noise.value_at(self.shoot_noise_clock_ms);
        let ox = nx / 16.0 * f * (1.0 - ads);
        let oy = SHOOT_Y_SWAY_BLOCKS * f * (1.0 - ads);
        let rot_y_deg = (ny_rad * f).to_degrees();
        ([ox, oy], rot_y_deg)
    }

    /// Reference helper re-exporting `ease_in_expo` for tests & callers.
    #[allow(dead_code)]
    pub(crate) fn ads_curve_value(ads: f32) -> f32 {
        ease_in_expo(ads)
    }

    /// Triggers recoil for one shot, applying TaCZ's ADS zoom recoil dampening formula.
    pub fn on_shoot_with_ads(&mut self, gun_data: &GunData, recoil_mult: f32, ads: f32, zoom: f32) {
        self.on_shoot_with_ads_split(gun_data, recoil_mult, recoil_mult, ads, zoom);
    }

    /// Triggers recoil with separate pitch and yaw attachment multipliers, matching
    /// `CameraSetupEvent.java:189-195` (`pitchSplineFunction`, `yawSplineFunction`).
    pub fn on_shoot_with_ads_split(
        &mut self,
        gun_data: &GunData,
        pitch_mult: f32,
        yaw_mult: f32,
        ads: f32,
        zoom: f32,
    ) {
        let ads = ads.clamp(0.0, 1.0);
        let zoom_div = zoom.max(1.0).sqrt().min(1.5);
        let ads_mult = (1.0 - ads) + ads / zoom_div;
        self.shoot_sway_elapsed_ms = 0.0;
        let Some(recoil) = &gun_data.recoil else {
            self.visual_kick = (self.visual_kick + 0.4).min(1.6);
            self.visual_pitch = (self.visual_pitch + 0.3 * pitch_mult * ads_mult).min(1.5);
            return;
        };
        let pitch = self.sample_spline(&recoil.pitch, pitch_mult * ads_mult);
        let yaw = self.sample_spline(&recoil.yaw, yaw_mult * ads_mult);
        let duration_s = pitch.duration().max(yaw.duration()).max(0.2);

        self.active = Some(ActiveRecoilCurve {
            pitch,
            yaw,
            elapsed_s: 0.0,
            duration_s,
            prev_pitch: 0.0,
            prev_yaw: 0.0,
        });
        self.visual_kick = (self.visual_kick + 1.0).min(1.6);
        self.visual_pitch = (self.visual_pitch + 0.65 * pitch_mult * ads_mult).min(1.5);
    }

    pub fn on_shoot(&mut self, gun_data: &GunData, recoil_mult: f32) {
        self.shoot_sway_elapsed_ms = 0.0;
        let Some(recoil) = &gun_data.recoil else {
            self.visual_kick = (self.visual_kick + 0.4).min(1.6);
            self.visual_pitch = (self.visual_pitch + 0.3 * recoil_mult).min(1.5);
            return;
        };
        let pitch = self.sample_spline(&recoil.pitch, recoil_mult);
        let yaw = self.sample_spline(&recoil.yaw, recoil_mult);
        let duration_s = pitch.duration().max(yaw.duration()).max(0.2);

        // 1:1 with TaCZ `CameraSetupEvent`: replacing the active curve with `prev = 0` makes
        // rapid full-auto naturally climb while single shots kick upward and recover cleanly.
        self.active = Some(ActiveRecoilCurve {
            pitch,
            yaw,
            elapsed_s: 0.0,
            duration_s,
            prev_pitch: 0.0,
            prev_yaw: 0.0,
        });
        self.visual_kick = (self.visual_kick + 1.0).min(1.6);
        self.visual_pitch = (self.visual_pitch + 0.65 * recoil_mult).min(1.5);
    }

    /// Advances the active recoil spline and returns `(delta_pitch_deg, delta_yaw_deg)` for this
    /// frame (positive `dp` = upward pitch kick, so `rot[1] - dp` pitches the camera upward).
    pub fn tick(&mut self, dt_s: f32) -> (f32, f32) {
        let dt = dt_s.max(0.0);
        self.shoot_sway_elapsed_ms = (self.shoot_sway_elapsed_ms + dt * 1000.0).min(SHOOT_SWAY_DURATION_MS + 1.0);
        self.shoot_noise_clock_ms += (dt * 1000.0).round() as i64;
        let mut dp = 0.0;
        let mut dy = 0.0;
        let mut cur_pitch = 0.0;
        let mut cur_yaw = 0.0;

        if let Some(c) = &mut self.active {
            c.elapsed_s += dt;
            let p = c.pitch.eval(c.elapsed_s);
            let y = c.yaw.eval(c.elapsed_s);
            dp = p - c.prev_pitch;
            dy = y - c.prev_yaw;
            c.prev_pitch = p;
            c.prev_yaw = y;
            cur_pitch = p;
            cur_yaw = y;
            if c.elapsed_s >= c.duration_s {
                self.active = None;
            }
        }

        self.pending_tick_dp += dp;
        self.pending_tick_dy += dy;

        // Decay ViewModel kickback smoothly.
        let decay = (-dt * 12.0).exp();
        self.visual_kick *= decay;
        self.visual_pitch *= decay;

        // Current 1:1 spline values in degrees (negative pitch = upward camera kick).
        self.current_pitch_offset = -cur_pitch;
        self.current_yaw_offset = -cur_yaw;
        (dp, dy)
    }

    /// Drains and returns `(delta_pitch_deg, delta_yaw_deg)` accumulated since the last client tick
    /// for applying directly to `host.set_local_rotation(rot[0] - dy, (rot[1] - dp).clamp(-90.0, 90.0))`.
    pub fn take_tick_delta(&mut self) -> (f32, f32) {
        let out = (self.pending_tick_dp, self.pending_tick_dy);
        self.pending_tick_dp = 0.0;
        self.pending_tick_dy = 0.0;
        out
    }

    /// Returns the exact unapplied sub-tick `(pitch_offset_deg, yaw_offset_deg)` to add inside
    /// `Hooks::camera_pose` so camera recoil stays silky smooth between 20 Hz ticks.
    pub fn subtick_visual_offset(&self) -> (f32, f32) {
        (-self.pending_tick_dp, -self.pending_tick_dy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    fn deagle_test_gun() -> GunData {
        from_jsonc_str(
            r#"{
                "ammo": "tacz:357mag",
                "bullet": { "damage": 12.0, "speed": 200.0 },
                "recoil": {
                    "pitch": [
                        { "time": 0.0, "value": [0.75, 0.75] },
                        { "time": 0.4, "value": [0.75, 0.75] },
                        { "time": 0.65, "value": [-0.225, -0.225] },
                        { "time": 1.1, "value": [0.0, 0.0] }
                    ],
                    "yaw": [
                        { "time": 0.0, "value": [-0.3, 0.3] },
                        { "time": 0.5, "value": [0.0, 0.0] }
                    ]
                }
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn deagle_natural_cubic_spline_peaks_and_returns_cleanly() {
        let gd = deagle_test_gun();
        let mut rc = RecoilController::default();
        rc.on_shoot(&gd, 1.0);
        assert!(rc.visual_kick > 0.5);

        // Step to t = 0.20s: natural cubic spline naturally peaks around 2.0..2.6 deg upward.
        for _ in 0..20 {
            rc.tick(0.01);
        }
        let upward_deg = -rc.current_pitch_offset;
        assert!(
            (2.0..=2.6).contains(&upward_deg),
            "deagle spline should peak in 2.0..2.6 deg upward at t=0.20s, got {upward_deg}"
        );
        // Symmetric yaw range [-0.3, 0.3] must sample non-zero yaw recoil.
        assert!(
            rc.current_yaw_offset.abs() > 0.01,
            "symmetric yaw range should not average to zero: {}",
            rc.current_yaw_offset
        );
        // Sub-tick visual offset matches unapplied accumulated deltas before tick drain.
        let (sub_p, sub_y) = rc.subtick_visual_offset();
        assert!((sub_p - rc.current_pitch_offset).abs() < 1e-4);
        assert!((sub_y - rc.current_yaw_offset).abs() < 1e-4);

        // After spline completes (t = 1.2s), camera returns cleanly to ~0.
        for _ in 0..100 {
            rc.tick(0.01);
        }
        assert!(rc.current_pitch_offset.abs() < 1e-4);
        assert!(rc.current_yaw_offset.abs() < 1e-4);
    }

    #[test]
    fn take_tick_delta_drains_and_rapid_shots_climb_upward() {
        let gd = deagle_test_gun();
        let mut rc = RecoilController::default();

        // Shot 1: advance near peak (t = 0.15s) and drain tick delta.
        rc.on_shoot(&gd, 1.0);
        for _ in 0..10 {
            rc.tick(0.015);
        }
        let (dp1, _) = rc.take_tick_delta();
        assert!(dp1 > 1.5, "shot 1 should kick upward before shot 2: {dp1}");
        assert_eq!(rc.take_tick_delta(), (0.0, 0.0));
        assert_eq!(rc.subtick_visual_offset(), (0.0, 0.0));

        // Shot 2 replaces active curve with prev_pitch = 0.0; even after full recovery,
        // the interrupted first shot leaves a real net upward climb.
        rc.on_shoot(&gd, 1.0);
        for _ in 0..130 {
            rc.tick(0.01);
        }
        let (dp2, _) = rc.take_tick_delta();
        assert!(
            dp2.abs() < 1e-3,
            "completed second shot returns to its own baseline: {dp2}"
        );
        assert!(
            dp1 + dp2 > 1.5,
            "two rapid shots must produce net upward climb: {}",
            dp1 + dp2
        );
    }

    #[test]
    fn spline_handles_constant_linear_and_reset() {
        let s_const = NaturalCubicSpline::from_points(&[(0.1, 2.5)]);
        assert!((s_const.eval(0.0) - 2.5).abs() < 1e-5);
        assert!((s_const.eval(0.5) - 2.5).abs() < 1e-5);

        let s_lin = NaturalCubicSpline::from_points(&[(0.0, 0.0), (0.5, 2.0)]);
        assert!((s_lin.eval(0.25) - 1.0).abs() < 1e-5);
        assert!((s_lin.eval(0.5) - 2.0).abs() < 1e-5);

        let gd = deagle_test_gun();
        let mut rc = RecoilController::default();
        rc.on_shoot(&gd, 1.0);
        rc.tick(0.1);
        rc.reset();
        assert_eq!(rc.take_tick_delta(), (0.0, 0.0));
        assert_eq!(rc.subtick_visual_offset(), (0.0, 0.0));
        assert_eq!(rc.current_pitch_offset, 0.0);
        assert_eq!(rc.current_yaw_offset, 0.0);
        assert_eq!(rc.visual_kick, 0.0);
    }

    #[test]
    fn shoot_sway_uses_300ms_ease_out_cubic_and_split_modifiers() {
        let gd = deagle_test_gun();
        let mut rc = RecoilController::default();
        rc.on_shoot_with_ads_split(&gd, 0.5, 2.0, 0.0, 1.0);
        let ([ox, oy], _ry) = rc.shoot_sway_offset(0.0);
        assert!((oy - SHOOT_Y_SWAY_BLOCKS).abs() < 1e-6);
        assert!(ox.abs() <= 0.2 / 16.0 + 1e-6);
        // At full ADS, shoot XY sway is cancelled by (1 - ads) while Y-rotation noise remains active.
        let ([ax, ay], _ary) = rc.shoot_sway_offset(1.0);
        assert_eq!((ax, ay), (0.0, 0.0));
        // After 300ms, shoot sway decays to zero.
        rc.tick(0.35);
        assert_eq!(rc.shoot_sway_offset(0.0), ([0.0, 0.0], 0.0));
    }
}
