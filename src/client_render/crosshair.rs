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

/// Tracks 3 independent hit / headshot / kill marker timestamps (`RenderCrosshairEvent.java`).
#[derive(Clone, Copy, Debug, Default)]
pub struct HitMarkerState {
    pub last_hit_ms: i64,
    pub last_head_ms: i64,
    pub last_kill_ms: i64,
}

impl HitMarkerState {
    pub fn record_hit(&mut self, now_ms: i64, is_headshot: bool, is_kill: bool) {
        if is_kill {
            self.last_kill_ms = now_ms;
        }
        if is_headshot {
            self.last_head_ms = now_ms;
        } else {
            self.last_hit_ms = now_ms;
        }
    }

    pub fn is_active(&self, now_ms: i64) -> bool {
        let ok = |ts: i64| ts > 0 && now_ms.saturating_sub(ts) <= HIT_MARKER_DURATION_MS;
        ok(self.last_hit_ms) || ok(self.last_head_ms) || ok(self.last_kill_ms)
    }

    fn active_timestamp(&self, now_ms: i64) -> Option<(i64, bool, bool)> {
        let ok = |ts: i64| ts > 0 && now_ms.saturating_sub(ts) <= HIT_MARKER_DURATION_MS;
        let hit_ok = ok(self.last_hit_ms);
        let head_ok = ok(self.last_head_ms);
        let kill_ok = ok(self.last_kill_ms);
        if !hit_ok && !head_ok && !kill_ok {
            return None;
        }
        let ts = [
            if hit_ok { self.last_hit_ms } else { 0 },
            if head_ok { self.last_head_ms } else { 0 },
            if kill_ok { self.last_kill_ms } else { 0 },
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        Some((ts, head_ok, kill_ok))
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

    if let Some((active_ts, is_headshot, is_kill)) = hit_marker.active_timestamp(now_ms) {
        let elapsed = (now_ms.saturating_sub(active_ts) as f32)
            .clamp(0.0, HIT_MARKER_DURATION_MS as f32);
        // Match `RenderCrosshairEvent.java:147-151`: fade fully to 0 over 300 ms, headshot red.
        let fade = (1.0 - elapsed / HIT_MARKER_DURATION_MS as f32).clamp(0.0, 1.0);
        let alpha = (fade * 255.0).round() as u32;
        let rgb = if is_headshot { 0x00FF0000 } else { 0x00FFFFFF };
        let color = (alpha << 24) | rgb;
        // Match `RenderCrosshairEvent.java:137`: kills expand outward by +4 px over 300 ms.
        let kill_expand = if is_kill {
            (now_ms.saturating_sub(hit_marker.last_kill_ms) as f32)
                .clamp(0.0, HIT_MARKER_DURATION_MS as f32)
                * 4.0
                / HIT_MARKER_DURATION_MS as f32
        } else {
            0.0
        };
        let d0 = crate::config::HIT_MARKER_START.get() - 1.0 + kill_expand;
        let d1 = d0 + 4.0;
        // Match `RenderCrosshairEvent.java`: 4 separate 8x8 quadrants expanding outward.
        if let Some((sprite_id, tex_w, tex_h)) = hit_marker_sprite
            && tex_w >= 16
            && tex_h >= 16
        {
            let hw = tex_w as f32 * 0.5;
            let hh = tex_h as f32 * 0.5;
            let q = 8.0;
            let offset = d0 + 1.0;
            let quads = [
                ([0.0, 0.0, hw, hh], [cx - offset - q, cy - offset - q, q, q]),
                ([hw, 0.0, hw, hh], [cx + offset, cy - offset - q, q, q]),
                ([0.0, hh, hw, hh], [cx - offset - q, cy + offset, q, q]),
                ([hw, hh, hw, hh], [cx + offset, cy + offset, q, q]),
            ];
            let mut ok_all = true;
            for (src, dst) in quads {
                if !draw.sprite(sprite_id, src, dst, Some(color)) {
                    ok_all = false;
                }
            }
            if ok_all {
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

    #[test]
    fn independent_hit_head_and_kill_timestamps_expire_separately() {
        let mut hm = HitMarkerState::default();
        hm.record_hit(1_000, false, false);
        hm.record_hit(1_200, true, false);
        hm.record_hit(1_250, false, true);
        let (ts, head, kill) = hm.active_timestamp(1_450).expect("still active");
        assert_eq!(ts, 1_250);
        assert!(head && kill);
        let (ts2, head2, kill2) = hm.active_timestamp(1_520).expect("kill active");
        assert_eq!(ts2, 1_250);
        assert!(!head2 && kill2);
        assert!(!hm.is_active(1_600));
    }
}
