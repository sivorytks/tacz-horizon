//! Crosshair and 300 ms hit/headshot/kill marker rendering via `DrawContext`.

use mod_api::DrawContext;

/// Duration (ms) a hitmarker stays visible after a hit.
pub const HIT_MARKER_DURATION_MS: i64 = 300;

/// Tracks the most recent hit/headshot/kill marker timestamp.
#[derive(Clone, Copy, Debug, Default)]
pub struct HitMarkerState {
    pub last_hit_ms: i64,
    pub is_headshot: bool,
    pub is_kill: bool,
}

impl HitMarkerState {
    pub fn record_hit(&mut self, now_ms: i64, is_headshot: bool, is_kill: bool) {
        self.last_hit_ms = now_ms;
        self.is_headshot = is_headshot;
        self.is_kill = is_kill;
    }

    pub fn is_active(&self, now_ms: i64) -> bool {
        self.last_hit_ms > 0 && now_ms.saturating_sub(self.last_hit_ms) <= HIT_MARKER_DURATION_MS
    }
}

/// Draws the firearm crosshair (when hip-firing or `show_crosshair`) and active hitmarkers.
pub fn draw_crosshair_and_markers(
    draw: &mut dyn DrawContext,
    now_ms: i64,
    is_aiming: bool,
    show_crosshair: bool,
    spread_px: f32,
    hit_marker: &HitMarkerState,
) {
    let [width, height] = draw.size();
    let cx = width * 0.5;
    let cy = height * 0.5;

    if !is_aiming || show_crosshair {
        let gap = spread_px.clamp(3.0, 24.0);
        let len = 5.0;
        let color = 0xFFFFFFFF;
        // Top, bottom, left, right 1px arms
        draw.fill([cx - 0.5, cy - gap - len, 1.0, len], color);
        draw.fill([cx - 0.5, cy + gap, 1.0, len], color);
        draw.fill([cx - gap - len, cy - 0.5, len, 1.0], color);
        draw.fill([cx + gap, cy - 0.5, len, 1.0], color);
    }

    if hit_marker.is_active(now_ms) {
        let color = if hit_marker.is_kill {
            0xFFFF3333
        } else if hit_marker.is_headshot {
            0xFFFFAA00
        } else {
            0xFFFFFFFF
        };
        let d0 = crate::config::HIT_MARKER_START.get() - 1.0;
        let d1 = d0 + 4.0;
        // 4 diagonal arms using small quads
        let arms = [
            ([cx - d1, cy - d1], [cx - d0, cy - d0]),
            ([cx + d0, cy - d0], [cx + d1, cy - d1]),
            ([cx - d1, cy + d1], [cx - d0, cy + d0]),
            ([cx + d0, cy + d0], [cx + d1, cy + d1]),
        ];
        for (a, b) in arms {
            draw.quad(
                [
                    [a[0], a[1] - 0.6],
                    [a[0], a[1] + 0.6],
                    [b[0], b[1] + 0.6],
                    [b[0], b[1] - 0.6],
                ],
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hitmarker_expires_after_300_ms() {
        let mut hm = HitMarkerState::default();
        hm.record_hit(1_000, true, false);
        assert!(hm.is_active(1_250));
        assert!(!hm.is_active(1_301));
    }
}
