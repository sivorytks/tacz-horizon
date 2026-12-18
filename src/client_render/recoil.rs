//! Gun recoil spline evaluation (`GunRecoil` pitch/yaw keyframes) and camera/visual kickback.

use crate::gunpack::gun_data::{GunData, RecoilKeyFrame};

#[derive(Clone, Debug)]
struct ActiveRecoilCurve {
    pitch: Vec<RecoilKeyFrame>,
    yaw: Vec<RecoilKeyFrame>,
    yaw_sign: f32,
    elapsed_s: f32,
    duration_s: f32,
    prev_pitch: f32,
    prev_yaw: f32,
}

fn eval_curve(kfs: &[RecoilKeyFrame], t: f32) -> f32 {
    if kfs.is_empty() {
        return 0.0;
    }
    if t <= kfs[0].time {
        let a = (t / kfs[0].time.max(1e-4)).clamp(0.0, 1.0);
        return (kfs[0].value[0] + kfs[0].value[1]) * 0.5 * a;
    }
    let last = kfs.len() - 1;
    if t >= kfs[last].time {
        return (kfs[last].value[0] + kfs[last].value[1]) * 0.5;
    }
    let idx = kfs.partition_point(|k| k.time <= t).saturating_sub(1);
    let k0 = &kfs[idx];
    let k1 = &kfs[(idx + 1).min(last)];
    let dt = (k1.time - k0.time).max(1e-5);
    let alpha = ((t - k0.time) / dt).clamp(0.0, 1.0);
    // Smoothstep interpolation
    let s = alpha * alpha * (3.0 - 2.0 * alpha);
    let v0 = (k0.value[0] + k0.value[1]) * 0.5;
    let v1 = (k1.value[0] + k1.value[1]) * 0.5;
    v0 + (v1 - v0) * s
}

/// Manages active recoil splines, visual gun kickback, and camera shake deltas.
#[derive(Clone, Debug, Default)]
pub struct RecoilController {
    active: Vec<ActiveRecoilCurve>,
    pub visual_kick: f32,
    pub visual_pitch: f32,
    pub current_pitch_offset: f32,
    pub current_yaw_offset: f32,
    shot_counter: u64,
}

impl RecoilController {
    pub fn on_shoot(&mut self, gun_data: &GunData, recoil_mult: f32) {
        self.shot_counter = self.shot_counter.wrapping_add(1);
        let yaw_sign = if self.shot_counter % 2 == 0 { 1.0 } else { -1.0 };

        let Some(recoil) = &gun_data.recoil else {
            self.visual_kick = (self.visual_kick + 0.4).min(1.6);
            self.visual_pitch = (self.visual_pitch + 0.3 * recoil_mult).min(1.5);
            return;
        };
        let mut pitch = recoil.pitch.clone();
        let mut yaw = recoil.yaw.clone();
        for k in &mut pitch {
            k.value[0] *= recoil_mult;
            k.value[1] *= recoil_mult;
        }
        for k in &mut yaw {
            k.value[0] *= recoil_mult;
            k.value[1] *= recoil_mult;
        }
        let max_p = pitch.last().map(|k| k.time).unwrap_or(0.0);
        let max_y = yaw.last().map(|k| k.time).unwrap_or(0.0);
        let duration_s = max_p.max(max_y).max(0.15);

        self.active.push(ActiveRecoilCurve {
            pitch,
            yaw,
            yaw_sign,
            elapsed_s: 0.0,
            duration_s,
            prev_pitch: 0.0,
            prev_yaw: 0.0,
        });
        self.visual_kick = (self.visual_kick + 1.0).min(1.6);
        self.visual_pitch = (self.visual_pitch + 0.65 * recoil_mult).min(1.5);
    }

    /// Advances recoil curves and returns `(delta_pitch_deg, delta_yaw_deg)` for this tick.
    pub fn tick(&mut self, dt_s: f32) -> (f32, f32) {
        let mut dp = 0.0;
        let mut dy = 0.0;
        for c in &mut self.active {
            c.elapsed_s += dt_s.max(0.0);
            let p = eval_curve(&c.pitch, c.elapsed_s);
            let y = eval_curve(&c.yaw, c.elapsed_s) * c.yaw_sign;
            dp += p - c.prev_pitch;
            dy += y - c.prev_yaw;
            c.prev_pitch = p;
            c.prev_yaw = y;
        }
        self.active.retain(|c| c.elapsed_s < c.duration_s);

        // Decay visual kick & camera shake offsets
        let decay = (-dt_s * 14.0).exp();
        self.visual_kick *= decay;
        self.visual_pitch *= decay;
        self.current_pitch_offset = (self.current_pitch_offset * decay) - dp;
        self.current_yaw_offset = (self.current_yaw_offset * decay) + dy;
        (dp, dy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn evaluates_recoil_spline_and_decays_kick() {
        let gd: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "bullet": { "damage": 9.0, "speed": 200.0 },
                "recoil": {
                    "pitch": [
                        { "time": 0.0, "value": [0.5, 0.5] },
                        { "time": 0.1, "value": [1.5, 1.5] },
                        { "time": 0.3, "value": [0.0, 0.0] }
                    ],
                    "yaw": [
                        { "time": 0.0, "value": [0.2, 0.2] },
                        { "time": 0.2, "value": [0.0, 0.0] }
                    ]
                }
            }"#,
        )
        .unwrap();

        let mut rc = RecoilController::default();
        rc.on_shoot(&gd, 1.0);
        assert!(rc.visual_kick > 0.5);
        let (dp, _dy) = rc.tick(0.05);
        assert!(dp.abs() > 0.0);
        for _ in 0..30 {
            rc.tick(0.02);
        }
        assert!(rc.visual_kick < 0.05);
    }
}
