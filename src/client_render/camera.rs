//! FOV calculation (`magnification_to_fov`) and ADS zoom helpers.

/// `CameraSetupEvent.WORLD_FOV_DYNAMICS` / `ITEM_MODEL_FOV_DYNAMICS` parameters from JAR bytecode:
/// `new SecondOrderDynamics(0.5f, 1.2f, 0.5f, 0.0f)`.
pub const CAMERA_FOV_DYNAMICS_PARAMS: (f32, f32, f32) = (0.5, 1.2, 0.5);

/// `FirstPersonRenderGunEvent.AIMING_DYNAMICS` raw JAR parameters (`(1.2, 1.2, 0.5)`),
/// paired with [`super::dynamics::TACZ_SPRING_RATE_SCALE`] for real-time `dt`.
pub const AIMING_DYNAMICS_PARAMS: (f32, f32, f32) = (1.2, 1.2, 0.5);

/// `FirstPersonRenderGunEvent.REFIT_OPENING_DYNAMICS` raw JAR parameters (`(1.0, 1.2, 0.5)`).
pub const REFIT_OPENING_DYNAMICS_PARAMS: (f32, f32, f32) = (1.0, 1.2, 0.5);

/// `FirstPersonRenderGunEvent.SWITCH_VIEW_DYNAMICS` raw JAR parameters (`(0.35, 1.2, 0.3)`).
pub const SWITCH_VIEW_DYNAMICS_PARAMS: (f32, f32, f32) = (0.35, 1.2, 0.3);

/// `Easing.easeInExpo(double)` from TaCZ `util/math/Easing.java:4-10`.
#[inline]
pub fn ease_in_expo(x: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        2f32.powf(10.0 * x - 10.0)
    }
}

/// Linearly steps ADS aiming progress matching TaCZ `LocalPlayerAim.aimProgressCalculate(float)`.
/// Advances by `dt_s / aim_time_s` toward `1.0` when aiming or `0.0` when releasing.
pub fn step_aim_progress(current: f32, is_aiming: bool, dt_s: f32, aim_time_s: f32) -> f32 {
    if aim_time_s <= 1e-4 {
        return if is_aiming { 1.0 } else { 0.0 };
    }
    let dt = dt_s.max(0.0);
    let step = dt / aim_time_s;
    if is_aiming {
        (current + step).clamp(0.0, 1.0)
    } else {
        (current - step).clamp(0.0, 1.0)
    }
}

/// Converts a base vertical FOV (degrees) and a magnification factor (>= 1.0) into zoomed FOV.
pub fn magnification_to_fov(base_fov_deg: f32, magnification: f32) -> f32 {
    if magnification <= 1.001 || !base_fov_deg.is_finite() {
        return base_fov_deg;
    }
    let half_rad = (base_fov_deg.clamp(1.0, 179.0) * 0.5).to_radians();
    let zoomed_half = (half_rad.tan() / magnification).atan();
    (zoomed_half.to_degrees() * 2.0).clamp(1.0, 179.0)
}

/// Computes the interpolated world FOV while aiming with a firearm, matching TaCZ
/// `CameraSetupEvent.applyScopeMagnification` (`getFovProgress` uses `Easing.easeInExpo`).
pub fn compute_gun_fov(base_fov_deg: f32, zoom: f32, ads_progress: f32) -> f32 {
    let ads = ads_progress.clamp(0.0, 1.0);
    if ads <= 0.001 || zoom <= 1.001 {
        return base_fov_deg;
    }
    let eased = ease_in_expo(ads);
    let mag = 1.0 + (zoom.max(1.0) - 1.0) * eased;
    magnification_to_fov(base_fov_deg, mag)
}

/// Default `ZoomConfig.SCREEN_DISTANCE_COEFFICIENT` (MDV133).
pub const DEFAULT_SCREEN_DISTANCE_COEFFICIENT: f32 = 1.33;
/// Default `ZoomConfig.ZOOM_SENSITIVITY_BASE_MULTIPLIER`.
pub const DEFAULT_ZOOM_SENSITIVITY_BASE_MULTIPLIER: f32 = 1.0;

/// TaCZ `MouseHandlerMixin`: how much a turn of the mouse counts while zoomed, by the screen
/// distance standard (MDV). `ads_progress` eases the zoom in as TaCZ's `easeInExpo` does and
/// blends `base_mult` linearly (`1.0 + (base_mult - 1.0) * ads_progress`).
pub fn zoom_sensitivity_with_base(
    base_fov_deg: f32,
    zoom: f32,
    ads_progress: f32,
    screen_dist_coeff: f32,
    base_mult: f32,
) -> f32 {
    let p = ads_progress.clamp(0.0, 1.0);
    let eased = ease_in_expo(p);
    let current = magnification_to_fov(base_fov_deg, 1.0 + (zoom.max(1.0) - 1.0) * eased);
    let coeff = screen_dist_coeff.max(0.0);
    let distance = |fov: f32| ((fov * 0.5).to_radians().tan() * coeff).atan();
    let ratio = if coeff <= 1e-6 {
        current / base_fov_deg.max(1.0)
    } else {
        distance(current) / distance(base_fov_deg).max(1e-6)
    };
    let mult = 1.0 + (base_mult.clamp(0.0, 2.0) - 1.0) * p;
    ratio * mult
}

/// Convenience wrapper with default MDV133 and `ZOOM_SENSITIVITY_BASE_MULTIPLIER = 1.0`.
pub fn zoom_sensitivity(base_fov_deg: f32, zoom: f32, ads_progress: f32) -> f32 {
    zoom_sensitivity_with_base(
        base_fov_deg,
        zoom,
        ads_progress,
        DEFAULT_SCREEN_DISTANCE_COEFFICIENT,
        DEFAULT_ZOOM_SENSITIVITY_BASE_MULTIPLIER,
    )
}

/// Clamps raw mouse pitch turn delta `yo` (`0.15` deg per unit in Minecraft) so the player's
/// pitch stays within `[-max_up_deg, +max_down_deg]` while crawling (`MouseHandlerMixin.java:68`).
#[inline]
pub fn clamp_crawl_pitch_delta(
    current_pitch_deg: f32,
    yo: f64,
    max_up_deg: f32,
    max_down_deg: f32,
) -> f64 {
    let min_pitch = -max_up_deg.abs() as f64;
    let max_pitch = max_down_deg.abs() as f64;
    let cur = current_pitch_deg as f64;
    let d_deg = yo * 0.15;
    let target = (cur + d_deg).clamp(min_pitch, max_pitch);
    (target - cur) / 0.15
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_zoom_turns_the_view_less() {
        assert!((zoom_sensitivity(70.0, 6.0, 0.0) - 1.0).abs() < 1e-5);
        let (near, far) = (zoom_sensitivity(70.0, 2.0, 1.0), zoom_sensitivity(70.0, 6.0, 1.0));
        assert!(far < near && near < 1.0);
        // `base_mult` interpolates linearly with `ads_progress`.
        let half = zoom_sensitivity_with_base(70.0, 1.0, 0.5, 1.33, 0.5);
        assert!((half - 0.75).abs() < 1e-5);
        // Crawl pitch clamp keeps pitch in [-45, +30].
        let clamped_down = clamp_crawl_pitch_delta(25.0, 100.0, 45.0, 30.0);
        assert!((25.0 + clamped_down * 0.15 - 30.0).abs() < 1e-5);
        let clamped_up = clamp_crawl_pitch_delta(-40.0, -100.0, 45.0, 30.0);
        assert!((-40.0 + clamped_up * 0.15 - (-45.0)).abs() < 1e-5);
    }

    #[test]
    fn magnification_reduces_fov_monotonically() {
        let base = 70.0;
        let z2 = magnification_to_fov(base, 2.0);
        let z4 = magnification_to_fov(base, 4.0);
        assert!(z2 < base && z2 > 30.0);
        assert!(z4 < z2 && z4 > 15.0);
    }

    #[test]
    fn step_aim_progress_matches_per_weapon_aim_time_and_fov_params() {
        assert_eq!(CAMERA_FOV_DYNAMICS_PARAMS, (0.5, 1.2, 0.5));
        // Pistol (0.10s) reaches full ADS twice as fast as rifle (0.20s).
        let p_half = step_aim_progress(0.0, true, 0.05, 0.10);
        let r_half = step_aim_progress(0.0, true, 0.05, 0.20);
        assert!((p_half - 0.5).abs() < 1e-5);
        assert!((r_half - 0.25).abs() < 1e-5);
        // Clamps to 1.0 when aiming and 0.0 when releasing.
        assert_eq!(step_aim_progress(0.9, true, 0.5, 0.2), 1.0);
        assert_eq!(step_aim_progress(0.1, false, 0.5, 0.2), 0.0);
    }

    #[test]
    fn compute_gun_fov_applies_ease_in_expo_matching_camera_setup_event() {
        assert_eq!(ease_in_expo(0.0), 0.0);
        assert_eq!(ease_in_expo(1.0), 1.0);
        assert!((ease_in_expo(0.5) - 2f32.powf(-5.0)).abs() < 1e-6);
        let fov_half = compute_gun_fov(70.0, 4.0, 0.5);
        // With easeInExpo(0.5)=0.03125, FOV stays close to hipfire early in the transition.
        assert!(fov_half > 64.0 && fov_half < 70.0, "expected easeInExpo FOV > 64, got {fov_half}");
        let fov_full = compute_gun_fov(70.0, 4.0, 1.0);
        assert!((fov_full - magnification_to_fov(70.0, 4.0)).abs() < 1e-4);
    }
}
