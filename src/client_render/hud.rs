//! Original TaCZ `GunHudOverlay` 1-to-1 port using `DrawContext` and dynamic GUI sprites.

use mod_api::DrawContext;

use super::display_data::AmmoCountStyle;
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::FireMode;

/// Registered GUI layer ID for TaCZ's weapon HUD.
pub const GUN_HUD_LAYER_ID: &str = "tacz:gun_hud";

/// Dynamic GUI sprite IDs for TaCZ's extracted `textures/hud/` icons.
pub const FIRE_MODE_AUTO_SPRITE_ID: &str = "tacz:hud/fire_mode_auto";
pub const FIRE_MODE_BURST_SPRITE_ID: &str = "tacz:hud/fire_mode_burst";
pub const FIRE_MODE_SEMI_SPRITE_ID: &str = "tacz:hud/fire_mode_semi";
pub const HEAT_BAR_SPRITE_ID: &str = "tacz:hud/heat_bar";
pub const HEAT_BASE_SPRITE_ID: &str = "tacz:hud/heat_base";

/// Embedded bytes for the 5 TaCZ HUD icon PNGs (`assets/tacz/textures/hud/*.png`).
pub const HUD_ICON_ASSETS: [(&str, &[u8]); 5] = [
    (FIRE_MODE_AUTO_SPRITE_ID, include_bytes!("../../assets/tacz/textures/hud/fire_mode_auto.png")),
    (FIRE_MODE_BURST_SPRITE_ID, include_bytes!("../../assets/tacz/textures/hud/fire_mode_burst.png")),
    (FIRE_MODE_SEMI_SPRITE_ID, include_bytes!("../../assets/tacz/textures/hud/fire_mode_semi.png")),
    (HEAT_BAR_SPRITE_ID, include_bytes!("../../assets/tacz/textures/hud/heat_bar.png")),
    (HEAT_BASE_SPRITE_ID, include_bytes!("../../assets/tacz/textures/hud/heat_base.png")),
];

/// Returns the HUD sprite ID for a weapon's active fire mode.
pub fn fire_mode_sprite_id(mode: FireMode) -> &'static str {
    match mode {
        FireMode::Auto => FIRE_MODE_AUTO_SPRITE_ID,
        FireMode::Burst => FIRE_MODE_BURST_SPRITE_ID,
        FireMode::Semi | FireMode::Unknown => FIRE_MODE_SEMI_SPRITE_ID,
    }
}

/// Converts a gunpack HUD texture `ResourceId` (e.g. `tacz:gun/hud/ak47`) into
/// the dynamic texture `Identifier` string registered under the `tacz` mod namespace.
pub fn dynamic_hud_sprite_id(tex_id: &ResourceId) -> String {
    let clean_path = tex_id.path().trim_start_matches('/');
    format!("tacz:hud/{}/{}", tex_id.namespace(), clean_path)
}

/// Formats the current magazine ammo count in `NORMAL` (`02d`) or `PERCENT` (`%`) style.
pub fn format_ammo_count(ammo: u32, max_ammo: u32, style: AmmoCountStyle) -> String {
    match style {
        AmmoCountStyle::Normal => format!("{ammo:03}"),
        AmmoCountStyle::Percent => {
            let max = max_ammo.max(1);
            let pct = ((ammo as f32 / max as f32) * 100.0).round() as u32;
            format!("{pct}%")
        }
    }
}


/// 5x7 bitmaps of Minecraft's default-font digits (and `%`), for text drawn at a fractional scale
/// (`DrawContext::text` has no scale; the original HUD draws ammo at 1.5x and reserve at 0.75x).
fn digit_rows(c: char) -> Option<[&'static str; 7]> {
    Some(match c {
        '0' => [".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###."],
        '1' => ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."],
        '2' => [".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####"],
        '3' => [".###.", "#...#", "....#", "..##.", "....#", "#...#", ".###."],
        '4' => ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#."],
        '5' => ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."],
        '6' => ["..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###."],
        '7' => ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#..."],
        '8' => [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."],
        '9' => [".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##.."],
        '%' => ["##..#", "##..#", "...#.", "..#..", ".#...", "#..##", "#..##"],
        _ => return None,
    })
}

fn draw_glyph_pass(draw: &mut dyn DrawContext, text: &str, x: f32, y: f32, scale: f32, argb: u32) {
    let mut cx = x;
    for ch in text.chars() {
        if let Some(rows) = digit_rows(ch) {
            for (ry, row) in rows.iter().enumerate() {
                let mut run_start: Option<usize> = None;
                let bytes = row.as_bytes();
                for rx in 0..=bytes.len() {
                    let on = rx < bytes.len() && bytes[rx] == b'#';
                    match (on, run_start) {
                        (true, None) => run_start = Some(rx),
                        (false, Some(start)) => {
                            draw.fill(
                                [
                                    cx + start as f32 * scale,
                                    y + ry as f32 * scale,
                                    (rx - start) as f32 * scale,
                                    scale,
                                ],
                                argb,
                            );
                            run_start = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        cx += 6.0 * scale;
    }
}

/// Draws digits at `scale` with the default font's drop shadow.
pub fn draw_scaled_digits(draw: &mut dyn DrawContext, text: &str, x: f32, y: f32, scale: f32, argb: u32) {
    let alpha = argb & 0xFF00_0000;
    let shadow = alpha | ((argb & 0x00FC_FCFC) >> 2);
    draw_glyph_pass(draw, text, x + scale, y + scale, scale, shadow);
    draw_glyph_pass(draw, text, x, y, scale, argb);
}

/// Formats the reserve ammo count (`∞` when unlimited/creative, else 4-digit zero-padded).
pub fn format_reserve_ammo(reserve: u32, infinite: bool) -> String {
    if infinite {
        "∞".to_owned()
    } else {
        format!("{:04}", reserve.min(9999))
    }
}

/// Inputs required to render `GunHudOverlay`.
#[derive(Clone, Debug)]
pub struct GunHudDrawInput<'a> {
    pub ammo: u32,
    pub max_ammo: u32,
    pub reserve: u32,
    pub infinite_reserve: bool,
    pub ammo_style: AmmoCountStyle,
    pub fire_mode: FireMode,
    pub hud_sprite: Option<(&'a str, u32, u32)>,
    pub has_hud_empty: bool,
    pub has_heat: bool,
    pub heat_ratio: f32,
    pub overheated: bool,
    pub fire_mode_sprite: Option<(&'a str, u32, u32)>,
    pub heat_base_sprite: Option<(&'a str, u32, u32)>,
    pub heat_bar_sprite: Option<(&'a str, u32, u32)>,
}

/// Draws the original TaCZ `GunHudOverlay` 1-to-1 (no neon/gradient styling).
pub fn draw_gun_hud(draw: &mut dyn DrawContext, input: &GunHudDrawInput<'_>) {
    let [width, height] = draw.size();
    if width <= 0.0 || height <= 0.0 {
        return;
    }

    // Vertical divider line at (width - 75, height - 43), 1x18 px, solid white
    draw.fill([width - 75.0, height - 43.0, 1.0, 18.0], 0xFFFFFFFF);

    // Current magazine ammo at (width - 70, height - 43), 1.5x scale (`%03d`).
    let cur_str = format_ammo_count(input.ammo, input.max_ammo, input.ammo_style);
    // Match `GunHudOverlay.java:66`: red only when `< 25%` AND `< 10` (or empty/overheated).
    let low_ammo = input.ammo == 0
        || (input.max_ammo > 0 && (input.ammo as f32) < (input.max_ammo as f32) * 0.25 && input.ammo < 10);
    let heat_ratio = input.heat_ratio.clamp(0.0, 1.0);
    let heat_color = |r: f32, over: bool| -> u32 {
        if over {
            0xFFFF5555
        } else if r >= 0.75 {
            0xFFFF8833
        } else if r >= 0.45 {
            0xFFFFFF55
        } else {
            0xFFFFFFFF
        }
    };
    let cur_color = if input.has_heat && (input.overheated || heat_ratio > 0.05) {
        heat_color(heat_ratio, input.overheated)
    } else if low_ammo {
        0xFFFF5555
    } else {
        0xFFFFFFFF
    };
    draw_scaled_digits(draw, &cur_str, width - 70.0, height - 43.0, 1.5, cur_color);

    // Reserve ammo (`%04d`, 0.8x scale, gray) to the right of the magazine count (`GunHudOverlay.java:100`).
    let res_str = format_reserve_ammo(input.reserve, input.infinite_reserve);
    let res_x = width - 70.0 + cur_str.chars().count() as f32 * 9.0 + 2.0;
    if res_str.chars().all(|c| c.is_ascii_digit()) {
        draw_scaled_digits(draw, &res_str, res_x, height - 43.0, 0.8, 0xFFAAAAAA);
    } else {
        draw.text(&res_str, [res_x, height - 43.0], 0xFFAAAAAA, true);
    }

    // Gun HUD silhouette texture at (width - 117, height - 44), 39x13 px
    if let Some((sprite_id, tex_w, tex_h)) = input.hud_sprite {
        let tint = if input.ammo == 0 && !input.has_hud_empty {
            0xFFFF5555
        } else {
            0xFFFFFFFF
        };
        draw.sprite(
            sprite_id,
            [0.0, 0.0, tex_w as f32, tex_h as f32],
            [width - 117.0, height - 44.0, 39.0, 13.0],
            Some(tint),
        );
    }

    // Fire mode icon under the reserve count: original PNG sprite when uploaded, else procedural fallback.
    let fx = res_x;
    let fy = height - 43.0 + 7.5;
    let white = 0xFFFFFFFF;
    let drew_mode = input.fire_mode_sprite.is_some_and(|(id, tw, th)| {
        draw.sprite(id, [0.0, 0.0, tw as f32, th as f32], [fx - 0.5, height - 38.0, 10.0, 10.0], Some(white))
    });
    if !drew_mode {
        let fy = height - 43.0 + 8.4;
        match input.fire_mode {
            FireMode::Semi | FireMode::Unknown => {
                draw.fill([fx + 1.0, fy, 5.0, 3.0], white);
                draw.fill([fx, fy + 1.0, 7.0, 1.0], white);
            }
            FireMode::Auto => {
                for i in 0..3 {
                    draw.fill([fx + i as f32 * 3.0, fy, 2.0, 3.0], white);
                }
            }
            FireMode::Burst => {
                draw.fill([fx, fy + 2.0, 2.0, 1.0], white);
                draw.fill([fx + 3.0, fy + 1.0, 2.0, 2.0], white);
                draw.fill([fx + 6.0, fy, 2.0, 3.0], white);
            }
        }
    }

    // Optional heat bar (only shown on weapons with heat enabled, matching TaCZ `HeatBarOverlay`).
    if input.has_heat {
        let ratio = heat_ratio;
        let fill_color = heat_color(ratio, input.overheated);
        let drew_base = input.heat_base_sprite.is_some_and(|(id, tw, th)| {
            draw.sprite(id, [0.0, 0.0, tw as f32, th as f32], [width - 117.0, height - 29.0, 39.0, 4.0], Some(0xFFFFFFFF))
        });
        if !drew_base {
            draw.fill([width - 117.0, height - 28.0, 39.0, 2.0], 0x80000000);
        }
        let drew_bar = ratio > 0.0 && input.heat_bar_sprite.is_some_and(|(id, tw, th)| {
            draw.sprite(id, [0.0, 0.0, tw as f32 * ratio, th as f32], [width - 117.0, height - 29.0, 39.0 * ratio, 4.0], Some(fill_color))
        });
        if !drew_bar {
            draw.fill(
                [width - 117.0, height - 28.0, 39.0 * ratio, 2.0],
                fill_color,
            );
        }

        // Center-screen gauge below crosshair (matching `java_m134_44_0.png` / `HeatBarOverlay`).
        let gx = width * 0.5 - 32.0;
        let gy = height * 0.5 + 16.0;
        let gw = 64.0;
        draw.fill([gx, gy + 3.0, gw, 2.0], 0x99000000);
        draw.fill([gx, gy, 1.0, 5.0], 0xFFFFFFFF);
        draw.fill([gx + gw - 1.0, gy, 1.0, 5.0], 0xFFFFFFFF);
        draw.fill([gx + gw * 0.5, gy + 1.0, 1.0, 3.0], 0xCCFFFFFF);
        if ratio > 0.0 {
            draw.fill([gx + 1.0, gy + 3.0, (gw - 2.0) * ratio, 2.0], fill_color);
        }
        let label = if input.overheated {
            "OVERHEAT!".to_owned()
        } else {
            format!("{:.1}%", ratio * 100.0)
        };
        let label_w = label.len() as f32 * 5.2;
        draw.text(&label, [width * 0.5 - label_w * 0.5, gy + 6.5], fill_color, true);
    }
}

/// Tracks the active bottom kill-streak counter (`KillAmountOverlay` from TaCZ 1.2.0).
#[derive(Clone, Copy, Debug, Default)]
pub struct KillStreakState {
    pub count: u32,
    pub last_kill_ms: i64,
}

impl KillStreakState {
    /// Records a kill at `now_ms`, extending the streak if the previous kill is within `duration_ms`.
    pub fn record_kill(&mut self, now_ms: i64, duration_ms: i64) {
        if duration_ms > 0
            && self.last_kill_ms > 0
            && now_ms.saturating_sub(self.last_kill_ms) <= duration_ms
        {
            self.count = self.count.saturating_add(1);
        } else {
            self.count = 1;
        }
        self.last_kill_ms = now_ms;
    }

    /// Formats the kill streak matching original `KillAmountOverlay` (`☠ x 01`..`☠ x 09`, `☠ x 10`+).
    pub fn format_text(&self) -> String {
        if self.count < 10 {
            format!("☠ x 0{}", self.count)
        } else {
            format!("☠ x {}", self.count)
        }
    }

    /// Fade alpha (`0..=255`) matching original `KillAmountOverlay`: solid for the first 2/3 of
    /// `duration_ms`, then linearly fading down to `15` over the final 1/3.
    pub fn alpha(&self, now_ms: i64, duration_ms: i64) -> Option<u8> {
        if self.count == 0 || self.last_kill_ms <= 0 || duration_ms <= 0 {
            return None;
        }
        let elapsed = now_ms.saturating_sub(self.last_kill_ms);
        if elapsed > duration_ms {
            return None;
        }
        let fade_start = duration_ms as f64 / 3.0 * 2.0;
        let alpha = if (elapsed as f64) <= fade_start {
            255
        } else {
            let denom = (duration_ms as f64 - fade_start).max(1.0);
            255 - (((elapsed as f64 - fade_start) / denom) * 240.0) as i32
        };
        Some(alpha.clamp(15, 255) as u8)
    }

    /// Packed `0xAARRGGBB` tint using TaCZ's `hsvToRgb((1 - min(count / 30, 1)) * 0.15, 0.75, 1.0)`.
    pub fn color_argb(&self, now_ms: i64, duration_ms: i64) -> Option<u32> {
        let a = self.alpha(now_ms, duration_ms)?;
        let hue = (1.0 - (self.count as f32 / 30.0).min(1.0)) * 0.15;
        let rgb = hsv_to_rgb(hue, 0.75, 1.0);
        Some(((a as u32) << 24) | rgb)
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let i = h6.floor() as i32;
    let f = h6 - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let (r, g, b) = match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    (((r * 255.0).round() as u32).clamp(0, 255) << 16)
        | (((g * 255.0).round() as u32).clamp(0, 255) << 8)
        | ((b * 255.0).round() as u32).clamp(0, 255)
}

/// Draws the original TaCZ `KillAmountOverlay` (`☠ x 01`...) centered above the hotbar.
pub fn draw_kill_amount(
    draw: &mut dyn DrawContext,
    now_ms: i64,
    streak: &KillStreakState,
    duration_seconds: f32,
) {
    let duration_ms = (duration_seconds.max(0.0) as f64 * 1000.0).round() as i64;
    let Some(argb) = streak.color_argb(now_ms, duration_ms) else {
        return;
    };
    let [width, height] = draw.size();
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let text = streak.format_text();
    let approx_w: f32 = text
        .chars()
        .map(|c| if c.is_ascii() { 6.0 } else { 8.0 })
        .sum();
    draw.text(&text, [width * 0.5 - approx_w * 0.5, height - 45.5], argb, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_normal_and_percent_ammo_counts() {
        assert_eq!(format_ammo_count(7, 30, AmmoCountStyle::Normal), "007");
        assert_eq!(format_ammo_count(30, 30, AmmoCountStyle::Normal), "030");
        assert_eq!(format_ammo_count(15, 30, AmmoCountStyle::Percent), "50%");
        assert_eq!(format_reserve_ammo(120, false), "0120");
        assert_eq!(format_reserve_ammo(0, true), "∞");
    }

    #[test]
    fn kill_streak_increments_resets_and_fades() {
        let mut ks = KillStreakState::default();
        assert_eq!(ks.alpha(1_000, 3_000), None);

        ks.record_kill(1_000, 3_000);
        assert_eq!(ks.count, 1);
        assert_eq!(ks.format_text(), "☠ x 01");
        assert_eq!(ks.alpha(2_900, 3_000), Some(255));
        let late = ks.alpha(3_500, 3_000).unwrap();
        assert!(late < 255 && late >= 15);
        assert_eq!(ks.alpha(4_001, 3_000), None);

        // Within combo window -> increments streak
        ks.record_kill(3_000, 3_000);
        assert_eq!(ks.count, 2);
        assert_eq!(ks.format_text(), "☠ x 02");

        // After window expires -> resets to 1
        ks.record_kill(7_000, 3_000);
        assert_eq!(ks.count, 1);

        // Double-digit formatting drops leading zero
        for t in 1..10 {
            ks.record_kill(7_000 + t * 100, 3_000);
        }
        assert_eq!(ks.count, 10);
        assert_eq!(ks.format_text(), "☠ x 10");
        assert!(ks.color_argb(8_000, 3_000).is_some());
    }
}
