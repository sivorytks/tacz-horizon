//! Rangefinder distance formatting and ballistic drop impact prediction
//! (`RangefinderManager.java` & `RangefinderImpactPredictionRender.java`).

/// Placeholder shown when no target is in range or while not aiming (`RangefinderManager.java:42`).
pub const MISS_TEXT: &str = "---";

/// Minimum ADS progress required before rangefinder activates (`RangefinderManager.java:110, 139`).
pub const MIN_AIM_PROGRESS: f32 = 0.9;

/// Exact model text scale constant (`RangefinderImpactPredictionRender.java:27`).
pub const MODEL_TEXT_SCALE: f32 = 0.006_666_667;

/// Fallback projection scale when matrix projection is degenerate (`RangefinderImpactPredictionRender.java:28`).
pub const FALLBACK_MODEL_PROJECTION_HALF_HEIGHT: f32 = 80.0;

/// Base half-size and edge thickness of the prediction box (`RangefinderImpactPredictionRender.java:29-30`).
pub const BOX_HALF_SIZE: f32 = 3.0;
pub const BOX_LINE_WIDTH: f32 = 1.0;

/// Zero-padded integer distance string matching `RangefinderManager.setDistanceText` (`:180-187`).
pub fn format_distance_text(distance: f64, max_distance: f32) -> String {
    if !distance.is_finite() || distance < 0.0 {
        return MISS_TEXT.to_owned();
    }
    let d_int = (distance + 0.5).floor() as i64;
    let max_int = (f64::from(max_distance.max(0.0)) + 0.5).floor() as i64;
    let width = max_int.to_string().len();
    let s = d_int.to_string();
    if s.len() >= width {
        s
    } else {
        format!("{}{s}", "0".repeat(width - s.len()))
    }
}

/// Iterative ballistic vertical drop solver matching `RangefinderManager.calculateDrop` (`:253-270`).
pub fn calculate_drop(
    distance: f64,
    look_y: f64,
    speed_per_tick: f32,
    gravity: f32,
    friction: f32,
) -> f64 {
    let mut traveled = 0.0_f64;
    let mut y = 0.0_f64;
    let mut speed = f64::from(speed_per_tick);
    let mut vy = look_y * speed;
    let drag = 1.0_f64 - f64::from(friction);
    let g = f64::from(gravity);
    for _ in 0..600 {
        if traveled >= distance || speed <= 1e-4 {
            break;
        }
        let step = speed.min(distance - traveled);
        let ratio = step / speed;
        y += vy * ratio;
        traveled += step;
        speed *= drag;
        vy = vy * drag - g;
    }
    y - look_y * distance
}

/// Computes normalized vertical projection offset (`impactProjectionY`) matching
/// `RangefinderManager.updateImpactPrediction` (`:209-214`).
pub fn compute_impact_projection_y(
    distance: f64,
    look_y: f64,
    speed_blocks_per_sec: f32,
    gravity: f32,
    friction: f32,
    fov_deg: f32,
) -> Option<f32> {
    if !distance.is_finite() || distance <= 0.0 || speed_blocks_per_sec <= 0.0 || fov_deg <= 0.0 {
        return None;
    }
    let drop = calculate_drop(distance, look_y, speed_blocks_per_sec / 20.0, gravity, friction);
    if !drop.is_finite() {
        return None;
    }
    let angle = (-drop).atan2(distance.max(0.001));
    let tan_half_fov = (f64::from(fov_deg).to_radians() * 0.5).tan();
    if tan_half_fov.abs() <= 1e-6 {
        return None;
    }
    let proj_y = (angle.tan() / tan_half_fov) as f32;
    proj_y.is_finite().then_some(proj_y)
}

/// Four-edge wireframe reticle box rectangles `[min_x, min_y, max_x, max_y]` matching
/// `RangefinderImpactPredictionRender.renderBox` (`:83-97`).
pub fn prediction_box_edges(y_offset: f32, scale: f32) -> [[f32; 4]; 4] {
    let clamped_y = y_offset.clamp(-1000.0, 1000.0);
    let half = BOX_HALF_SIZE * scale.max(0.01);
    let min_x = -half;
    let max_x = half;
    let min_y = clamped_y - half;
    let max_y = clamped_y + half;
    [
        [min_x, min_y, max_x, min_y + BOX_LINE_WIDTH],
        [min_x, max_y - BOX_LINE_WIDTH, max_x, max_y],
        [min_x, min_y, min_x + BOX_LINE_WIDTH, max_y],
        [max_x - BOX_LINE_WIDTH, min_y, max_x, max_y],
    ]
}

/// Calibrates vertical offset matching `RangefinderImpactPredictionRender.getCalibratedYOffset` (`:65-75`).
pub fn calibrated_y_offset(
    gui_height: f32,
    impact_projection_y: f32,
    projected_y0: f32,
    projected_y1: f32,
) -> f32 {
    let target = gui_height * 0.5 + impact_projection_y * gui_height * 0.5;
    let dy = projected_y1 - projected_y0;
    if projected_y0.is_finite() && projected_y1.is_finite() && dy.abs() >= 1e-4 {
        ((target - projected_y0) / dy).clamp(-1000.0, 1000.0)
    } else {
        impact_projection_y * FALLBACK_MODEL_PROJECTION_HALF_HEIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_distance_text_with_zero_padding_matching_java() {
        assert_eq!(format_distance_text(42.4, 512.0), "042");
        assert_eq!(format_distance_text(42.6, 512.0), "043");
        assert_eq!(format_distance_text(1200.0, 512.0), "1200");
        assert_eq!(format_distance_text(-1.0, 512.0), MISS_TEXT);
        assert_eq!(format_distance_text(f64::NAN, 512.0), MISS_TEXT);
    }

    #[test]
    fn ballistic_drop_and_projection_y_match_java_loop() {
        // Zero gravity -> zero drop -> zero projection offset.
        assert!(calculate_drop(100.0, 0.0, 10.0, 0.0, 0.0).abs() < 1e-9);
        assert!(compute_impact_projection_y(100.0, 0.0, 200.0, 0.0, 0.0, 70.0).unwrap().abs() < 1e-6);
        // Positive gravity drops downward (negative `drop`) -> positive `impact_projection_y` (lower on screen).
        let drop = calculate_drop(100.0, 0.0, 10.0, 0.05, 0.01);
        assert!(drop < 0.0, "expected negative drop, got {drop}");
        let proj = compute_impact_projection_y(100.0, 0.0, 200.0, 0.05, 0.01, 70.0).unwrap();
        assert!(proj > 0.0, "expected positive projection Y below crosshair, got {proj}");
        // Stronger zoom (smaller FOV) amplifies vertical reticle offset.
        let proj_zoom = compute_impact_projection_y(100.0, 0.0, 200.0, 0.05, 0.01, 20.0).unwrap();
        assert!(proj_zoom > proj);
    }

    #[test]
    fn prediction_box_and_calibration_match_java_constants() {
        let edges = prediction_box_edges(10.0, 1.0);
        assert_eq!(edges[0], [-3.0, 7.0, 3.0, 8.0]);
        assert_eq!(edges[1], [-3.0, 12.0, 3.0, 13.0]);
        assert_eq!(edges[2], [-3.0, 7.0, -2.0, 13.0]);
        assert_eq!(edges[3], [2.0, 7.0, 3.0, 13.0]);
        // Degenerate projection falls back to `impact_projection_y * 80.0`.
        assert!((calibrated_y_offset(240.0, 0.25, 100.0, 100.0) - 20.0).abs() < 1e-4);
        // Linear calibration solves `(target - y0) / (y1 - y0)`.
        assert!((calibrated_y_offset(200.0, 0.5, 100.0, 105.0) - 10.0).abs() < 1e-4);
    }
}
