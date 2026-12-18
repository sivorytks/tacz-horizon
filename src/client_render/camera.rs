//! FOV calculation (`magnification_to_fov`) and ADS zoom helpers.

/// Converts a base vertical FOV (degrees) and a magnification factor (>= 1.0) into zoomed FOV.
pub fn magnification_to_fov(base_fov_deg: f32, magnification: f32) -> f32 {
    if magnification <= 1.001 || !base_fov_deg.is_finite() {
        return base_fov_deg;
    }
    let half_rad = (base_fov_deg.clamp(1.0, 179.0) * 0.5).to_radians();
    let zoomed_half = (half_rad.tan() / magnification).atan();
    (zoomed_half.to_degrees() * 2.0).clamp(1.0, 179.0)
}

/// Computes the interpolated world FOV while aiming with a firearm.
pub fn compute_gun_fov(base_fov_deg: f32, iron_zoom: f32, ads_progress: f32) -> f32 {
    let ads = ads_progress.clamp(0.0, 1.0);
    if ads <= 0.001 {
        return base_fov_deg;
    }
    let target = magnification_to_fov(base_fov_deg, iron_zoom.max(1.0));
    base_fov_deg + (target - base_fov_deg) * ads
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnification_reduces_fov_monotonically() {
        let base = 70.0;
        let z2 = magnification_to_fov(base, 2.0);
        let z4 = magnification_to_fov(base, 4.0);
        assert!(z2 < base && z2 > 30.0);
        assert!(z4 < z2 && z4 > 15.0);
    }
}
