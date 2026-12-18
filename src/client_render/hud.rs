//! Original TaCZ `GunHudOverlay` 1-to-1 port using `DrawContext` and dynamic GUI sprites.

use mod_api::DrawContext;

use super::display_data::AmmoCountStyle;
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::FireMode;

/// Registered GUI layer ID for TaCZ's weapon HUD.
pub const GUN_HUD_LAYER_ID: &str = "tacz:gun_hud";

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
    let low_ammo = input.ammo == 0 || (input.max_ammo > 0 && input.ammo <= input.max_ammo / 4);
    let cur_color = if low_ammo { 0xFFFF5555 } else { 0xFFFFFFFF };
    draw_scaled_digits(draw, &cur_str, width - 70.0, height - 43.0, 1.5, cur_color);

    // Reserve ammo (`%04d`, 0.75x scale, gray) to the right of the magazine count.
    let res_str = format_reserve_ammo(input.reserve, input.infinite_reserve);
    let res_x = width - 70.0 + cur_str.chars().count() as f32 * 9.0 + 2.5;
    if res_str.chars().all(|c| c.is_ascii_digit()) {
        draw_scaled_digits(draw, &res_str, res_x, height - 43.0 + 0.5, 0.75, 0xFFAAAAAA);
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

    // Fire mode icon under the reserve count: a rounded bar (semi), three bars (auto), stepped bars (burst).
    let fx = res_x;
    let fy = height - 43.0 + 8.4;
    let white = 0xFFFFFFFF;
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

    // Optional heat bar (only shown on weapons with heat enabled)
    if input.has_heat {
        let ratio = input.heat_ratio.clamp(0.0, 1.0);
        draw.fill([width - 117.0, height - 28.0, 39.0, 2.0], 0x80000000);
        let fill_color = if input.overheated {
            0xFFFF5555
        } else {
            0xFFFFFFFF
        };
        draw.fill(
            [width - 117.0, height - 28.0, 39.0 * ratio, 2.0],
            fill_color,
        );
    }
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
}
