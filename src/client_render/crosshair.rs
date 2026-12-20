//! Crosshair and 300 ms hit/headshot/kill marker rendering via `DrawContext`.

use mod_api::DrawContext;

/// Dynamic GUI sprite identifier for TaCZ's `textures/crosshair/hit/hit_marker.png`.
pub const HIT_MARKER_SPRITE_ID: &str = "tacz:hud/crosshair/hit_marker";

/// All 22 `CrosshairType` identifiers matching TaCZ 1.2.0 `CrosshairType.class`.
pub const CROSSHAIR_TYPES: [&str; 22] = [
    "empty", "dot_1", "circle_1", "circle_2", "circle_3", "cross_1", "cross_2", "cross_3",
    "cross_4", "cross_5", "cross_6", "line_1", "line_2", "line_3", "square_1", "square_2",
    "square_3", "square_4", "square_5", "square_6", "trident_1", "trident_2",
];

/// Returns the `CrosshairType` name for a config index (clamped to `CROSSHAIR_TYPES`).
pub fn crosshair_type_name(index: usize) -> &'static str {
    CROSSHAIR_TYPES.get(index).copied().unwrap_or("dot_1")
}

/// Dynamic GUI sprite identifier for a `CrosshairType` PNG.
pub fn crosshair_sprite_id(name: &str) -> String {
    format!("tacz:hud/crosshair/normal/{name}")
}

/// Raw PNG bytes for the 22 extracted `assets/tacz/textures/crosshair/normal/*.png` sprites.
pub fn crosshair_png_bytes(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "empty" => include_bytes!("../../assets/tacz/textures/crosshair/normal/empty.png"),
        "dot_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/dot_1.png"),
        "circle_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/circle_1.png"),
        "circle_2" => include_bytes!("../../assets/tacz/textures/crosshair/normal/circle_2.png"),
        "circle_3" => include_bytes!("../../assets/tacz/textures/crosshair/normal/circle_3.png"),
        "cross_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_1.png"),
        "cross_2" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_2.png"),
        "cross_3" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_3.png"),
        "cross_4" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_4.png"),
        "cross_5" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_5.png"),
        "cross_6" => include_bytes!("../../assets/tacz/textures/crosshair/normal/cross_6.png"),
        "line_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/line_1.png"),
        "line_2" => include_bytes!("../../assets/tacz/textures/crosshair/normal/line_2.png"),
        "line_3" => include_bytes!("../../assets/tacz/textures/crosshair/normal/line_3.png"),
        "square_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_1.png"),
        "square_2" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_2.png"),
        "square_3" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_3.png"),
        "square_4" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_4.png"),
        "square_5" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_5.png"),
        "square_6" => include_bytes!("../../assets/tacz/textures/crosshair/normal/square_6.png"),
        "trident_1" => include_bytes!("../../assets/tacz/textures/crosshair/normal/trident_1.png"),
        "trident_2" => include_bytes!("../../assets/tacz/textures/crosshair/normal/trident_2.png"),
        _ => return None,
    })
}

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
#[allow(clippy::too_many_arguments)]
pub fn draw_crosshair_and_markers(
    draw: &mut dyn DrawContext,
    now_ms: i64,
    is_aiming: bool,
    show_crosshair: bool,
    spread_px: f32,
    crosshair_empty: bool,
    crosshair_sprite: Option<(&str, u32, u32)>,
    hit_marker: &HitMarkerState,
    hit_marker_sprite: Option<(&str, u32, u32)>,
) {
    let [width, height] = draw.size();
    let cx = width * 0.5;
    let cy = height * 0.5;

    if (!is_aiming || show_crosshair) && !crosshair_empty {
        let gap = spread_px.clamp(3.0, 24.0);
        // Match `RenderCrosshairEvent.java:115, 118`: 16x16 centered sprite at alpha 0.9.
        let drew_sprite = crosshair_sprite.is_some_and(|(id, tex_w, tex_h)| {
            draw.sprite(
                id,
                [0.0, 0.0, tex_w as f32, tex_h as f32],
                [cx - 8.0, cy - 8.0, 16.0, 16.0],
                Some(0xE6FFFFFF),
            )
        });
        if !drew_sprite {
            let len = 5.0;
            let color = 0xFFFFFFFF;
            // Top, bottom, left, right 1px arms
            draw.fill([cx - 0.5, cy - gap - len, 1.0, len], color);
            draw.fill([cx - 0.5, cy + gap, 1.0, len], color);
            draw.fill([cx - gap - len, cy - 0.5, len, 1.0], color);
            draw.fill([cx + gap, cy - 0.5, len, 1.0], color);
        }
    }

    if hit_marker.is_active(now_ms) {
        let elapsed = (now_ms.saturating_sub(hit_marker.last_hit_ms) as f32)
            .clamp(0.0, HIT_MARKER_DURATION_MS as f32);
        // Match `RenderCrosshairEvent.java:147-151`: fade fully to 0 over 300 ms, headshot red.
        let fade = (1.0 - elapsed / HIT_MARKER_DURATION_MS as f32).clamp(0.0, 1.0);
        let alpha = (fade * 255.0).round() as u32;
        let rgb = if hit_marker.is_headshot {
            0x00FF0000
        } else {
            0x00FFFFFF
        };
        let color = (alpha << 24) | rgb;
        // Match `RenderCrosshairEvent.java:137`: kills expand outward by +4 px over 300 ms.
        let kill_expand = if hit_marker.is_kill {
            elapsed * 4.0 / HIT_MARKER_DURATION_MS as f32
        } else {
            0.0
        };
        let d0 = crate::config::HIT_MARKER_START.get() - 1.0 + kill_expand;
        let d1 = d0 + 4.0;
        if let Some((sprite_id, tex_w, tex_h)) = hit_marker_sprite {
            let size = (d1 * 2.0 + 1.0).max(12.0);
            let half = size * 0.5;
            if draw.sprite(
                sprite_id,
                [0.0, 0.0, tex_w as f32, tex_h as f32],
                [cx - half, cy - half, size, size],
                Some(color),
            ) {
                return;
            }
        }
        // Fallback: 4 diagonal arms using small quads if texture is unavailable.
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
