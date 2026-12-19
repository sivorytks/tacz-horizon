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

/// Computes the interpolated world FOV while aiming with a firearm, matching TaCZ
/// `CameraSetupEvent.applyScopeMagnification` (`mag = 1 + (zoom - 1) * ads`).
pub fn compute_gun_fov(base_fov_deg: f32, zoom: f32, ads_progress: f32) -> f32 {
    let ads = ads_progress.clamp(0.0, 1.0);
    if ads <= 0.001 || zoom <= 1.001 {
        return base_fov_deg;
    }
    let mag = 1.0 + (zoom.max(1.0) - 1.0) * ads;
    magnification_to_fov(base_fov_deg, mag)
}

/// TaCZ `MouseHandlerMixin`: how much a turn of the mouse counts while zoomed, by the screen
/// distance standard (MDV133). `ads_progress` eases the zoom in as TaCZ's `easeInExpo` does.
pub fn zoom_sensitivity(base_fov_deg: f32, zoom: f32, ads_progress: f32) -> f32 {
    let ads = ads_progress.clamp(0.0, 1.0);
    let eased = if ads <= 0.0 { 0.0 } else { 2f32.powf(10.0 * ads - 10.0) };
    let current = magnification_to_fov(base_fov_deg, 1.0 + (zoom.max(1.0) - 1.0) * eased);
    let distance = |fov: f32| ((fov * 0.5).to_radians().tan() * 1.33).atan();
    distance(current) / distance(base_fov_deg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_zoom_turns_the_view_less() {
        assert!((zoom_sensitivity(70.0, 6.0, 0.0) - 1.0).abs() < 1e-5);
        let (near, far) = (zoom_sensitivity(70.0, 2.0, 1.0), zoom_sensitivity(70.0, 6.0, 1.0));
        assert!(far < near && near < 1.0);
    }

    #[test]
    fn magnification_reduces_fov_monotonically() {
        let base = 70.0;
        let z2 = magnification_to_fov(base, 2.0);
        let z4 = magnification_to_fov(base, 4.0);
        assert!(z2 < base && z2 > 30.0);
        assert!(z4 < z2 && z4 > 15.0);
    }
}
