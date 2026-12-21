//! First-person Bedrock firearm renderer via `BlockEntityDrawContext` inside `Hooks::render_hand`.

use mod_api::BlockEntityDrawContext;

use super::anim_fsm::GunAnimationStateContext;
use super::animation::slerp_euler_zyx_deg;
use super::bedrock_geo::{BakedBone, BakedGeoModel, BedrockUv, compute_face_uv, to_horizon_pos};
use super::mounted::{Mounted, bone_override, mount_bone, scope_view};
use super::sway::WeaponSwayOutput;
use crate::gunpack::ResourceId;

/// Converts a gunpack UV texture `ResourceId` (e.g. `tacz:gun/uv/ak47`) into
/// the dynamic texture `Identifier` string registered under the `tacz` mod namespace.
pub fn dynamic_gun_uv_sprite_id(tex_id: &ResourceId) -> String {
    let clean_path = tex_id.path().trim_start_matches('/');
    format!("tacz:gun_uv/{}/{}", tex_id.namespace(), clean_path)
}

/// Column-major 4x4 matrix mirroring the draw context's pose stack so CPU code can learn where a
/// bone ends up in view space (the draw API only lets a pose be applied, not read back).
#[derive(Clone, Copy, Debug)]
struct Mat([f32; 16]);

impl Mat {
    const IDENTITY: Mat = Mat([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    fn mul(self, o: Mat) -> Mat {
        let mut r = [0.0f32; 16];
        for c in 0..4 {
            for row in 0..4 {
                let mut v = 0.0;
                for k in 0..4 {
                    v += self.0[k * 4 + row] * o.0[c * 4 + k];
                }
                r[c * 4 + row] = v;
            }
        }
        Mat(r)
    }

    fn translation(t: [f32; 3]) -> Mat {
        let mut m = Mat::IDENTITY;
        m.0[12] = t[0];
        m.0[13] = t[1];
        m.0[14] = t[2];
        m
    }

    fn scaling(s: [f32; 3]) -> Mat {
        let mut m = Mat::IDENTITY;
        m.0[0] = s[0];
        m.0[5] = s[1];
        m.0[10] = s[2];
        m
    }

    fn rotation(axis: [f32; 3], deg: f32) -> Mat {
        let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt().max(1e-9);
        let (x, y, z) = (axis[0] / len, axis[1] / len, axis[2] / len);
        let (s, c) = deg.to_radians().sin_cos();
        let t = 1.0 - c;
        Mat([
            t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0.0,
            t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0.0,
            t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
        ]
    }
}

/// Reusable per-frame scratch buffers for first-person weapon rendering.
#[derive(Default)]
pub struct FpScratch {
    stack: Vec<Mat>,
    /// Unused placeholder retained for API compatibility (`pip_hand_drawn` uses `HandDrawn::view_proj`).
    pub view_bob: Option<(f32, f32)>,
}

/// The first-person draw context plus a mirrored pose matrix and borrowed scratch buffer.
struct TrackedDraw<'a> {
    draw: &'a mut dyn BlockEntityDrawContext,
    m: Mat,
    stack: &'a mut Vec<Mat>,
}

impl TrackedDraw<'_> {
    fn push(&mut self) {
        self.stack.push(self.m);
        self.draw.push();
    }
    fn pop(&mut self) {
        if let Some(m) = self.stack.pop() {
            self.m = m;
        }
        self.draw.pop();
    }
    fn translate(&mut self, by: [f32; 3]) {
        self.m = self.m.mul(Mat::translation(by));
        self.draw.translate(by);
    }
    fn rotate_about(&mut self, axis: [f32; 3], degrees: f32, pivot: [f32; 3]) {
        let r = Mat::translation(pivot)
            .mul(Mat::rotation(axis, degrees))
            .mul(Mat::translation([-pivot[0], -pivot[1], -pivot[2]]));
        self.m = self.m.mul(r);
        self.draw.rotate_about(axis, degrees, pivot);
    }
    fn scale(&mut self, by: [f32; 3]) {
        self.m = self.m.mul(Mat::scaling(by));
        self.draw.scale(by);
    }
    fn bone_faces(
        &mut self,
        bone: &BakedBone,
        sprite: &str,
        tint: u32,
        skip_behind_lens: bool,
    ) -> bool {
        if bone.faces.is_empty() {
            return true;
        }
        let part = if skip_behind_lens && bone.part_aim.is_some() {
            bone.part_aim.as_ref()
        } else {
            bone.part.as_ref()
        };
        part.is_none_or(|p| self.draw.model_part(p, sprite, tint))
    }
    fn quad(&mut self, sprite: &str, corners: [[f32; 3]; 4], uv: [f32; 4], tint: u32) -> bool {
        self.draw.quad(sprite, corners, uv, tint)
    }
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub(crate) fn shell_bone_index(name: &str) -> Option<usize> {
    let head = name.get(..5)?;
    if !head.eq_ignore_ascii_case("shell") {
        return None;
    }
    match &name[5..] {
        "" => Some(0),
        rest => rest.parse::<usize>().ok(),
    }
}

/// Positioning helpers that are never drawn.
const HIDDEN_BONES: &[&str] = &[
    "camera", "views", "view", "idle_view", "iron_view", "scope_view", "refit_view", "positioning",
    "fixed", "ground", "thirdperson_hand", "constraint", "stock_pos", "muzzle_pos", "scope_pos",
    "grip_pos", "laser_pos",
    // Uninstalled attachment/extended-mag bones are hidden by default (TaCZ conventions).
    // Note: keep `extend_magazine` out of this list — it is a mesh child of `mag_extended_3`
    // (e.g. M4A1) and is already hidden whenever its parent `mag_extended_3` is skipped.
    "mag_extended_1", "mag_extended_2", "mag_extended_3", "mag_extended_4",
    "mount", "sight_folded", "sight_folded2", "sight_folded3", "sight_folded_illuminated",
    "iron_sight_folded", "handguard_tactical", "handguard_tac", "laser_adapter",
    "oem_stock_heavy", "oem_stock_light", "ar_stock_adapter",
];

fn is_any(name: &str, list: &[&str]) -> bool {
    list.iter().any(|n| name.eq_ignore_ascii_case(n))
}

fn ends_with_ignore_case(name: &str, suffix: &str) -> bool {
    let (n, s) = (name.as_bytes(), suffix.as_bytes());
    n.len() >= s.len() && n[n.len() - s.len()..].eq_ignore_ascii_case(s)
}

pub(crate) fn should_skip_bone(
    name: &str,
    muzzle_flash_active: bool,
    ammo_count: u32,
    show_additional_mag: bool,
) -> bool {
    should_skip_bone_with_chamber(name, muzzle_flash_active, ammo_count, ammo_count > 0, show_additional_mag)
}

pub(crate) fn should_skip_bone_with_chamber(
    name: &str,
    muzzle_flash_active: bool,
    ammo_count: u32,
    has_bullet_in_barrel: bool,
    show_additional_mag: bool,
) -> bool {
    shell_bone_index(name).is_some()
        || is_any(name, HIDDEN_BONES)
        || (name.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("refit_"))
            && ends_with_ignore_case(name, "_view"))
        || (!muzzle_flash_active && name.eq_ignore_ascii_case("muzzle_flash"))
        || (!has_bullet_in_barrel && name.eq_ignore_ascii_case("bullet_in_barrel"))
        || (ammo_count == 0
            && is_any(name, &["bullet_in_mag", "bullet_chain", "bullet", "bullet2"]))
        || (!show_additional_mag && name.eq_ignore_ascii_case("additional_magazine"))
}

/// Boosts packed block light during the ~55 ms muzzle flash window (1:1 with TaCZ
/// `MuzzleParticleManager.getFirstPersonModelLight`), preserving sky light in both Horizon's
/// `0xBBSS` `(block<<8 | sky)` and vanilla's `(sky<<20 | block<<4)` encodings.
pub fn boost_muzzle_light(orig: u32, intensity: f32) -> u32 {
    let k = intensity.clamp(0.0, 1.0);
    if orig > 0xFFFF {
        let block = ((orig >> 4) & 0xF) as f32;
        let sky = (orig >> 20) & 0xF;
        let new_block = (block + 10.0 * k).min(15.0).round() as u32;
        (sky << 20) | (new_block << 4)
    } else {
        let sky = orig & 0xFF;
        let block_16 = ((orig >> 8) & 0xFF) as f32;
        let new_block_16 = (block_16 + 160.0 * k).min(240.0).round() as u32;
        (new_block_16 << 8) | sky
    }
}

fn fullbright_like(orig: u32) -> u32 {
    if orig > 0xFFFF { 0x00F0_00F0 } else { 0xF0F0 }
}

/// Renders a static clone of the `magazine` bone subtree (matching TaCZ
/// `BedrockGunModel.renderAdditionalMagazine`) inside `additional_magazine`'s animated pose.
fn draw_mag_clone_recursive(
    draw: &mut TrackedDraw<'_>,
    model: &BakedGeoModel,
    bone_idx: usize,
    ammo_count: u32,
    gun_sprite: &str,
    gun_tint: u32,
) {
    let bone = &model.bones[bone_idx];
    if should_skip_bone(&bone.name, false, ammo_count, true) {
        return;
    }
    let pivot_blk = to_horizon_pos(bone.pivot);
    let [bx, by, bz] = bone.bind_rotation;
    let has_rot = bx.abs() > 1e-4 || by.abs() > 1e-4 || bz.abs() > 1e-4;
    if has_rot {
        draw.push();
        if bz.abs() > 1e-4 {
            draw.rotate_about([0.0, 0.0, 1.0], bz, pivot_blk);
        }
        if by.abs() > 1e-4 {
            draw.rotate_about([0.0, 1.0, 0.0], -by, pivot_blk);
        }
        if bx.abs() > 1e-4 {
            draw.rotate_about([1.0, 0.0, 0.0], -bx, pivot_blk);
        }
    }
    let _ = draw.bone_faces(bone, gun_sprite, gun_tint, false);
    for &child_idx in &bone.children {
        draw_mag_clone_recursive(draw, model, child_idx, ammo_count, gun_sprite, gun_tint);
    }
    if has_rot {
        draw.pop();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bone_recursive(
    draw: &mut TrackedDraw<'_>,
    muzzle_out: &mut FpMarks,
    model: &BakedGeoModel,
    bone_idx: usize,
    anim: &GunAnimationStateContext,
    ads: f32,
    muzzle_flash_active: bool,
    ammo_count: u32,
    show_additional_mag: bool,
    gun_sprite: &str,
    gun_tint: u32,
    hand_sprite: Option<(&str, bool)>,
    flash_sprite: &str,
    flash_real: Option<f32>,
    mounted: &[Mounted],
    text_show: Option<&std::collections::HashMap<String, crate::client_render::display_data::TextShowEntry>>,
) {
    let bone = &model.bones[bone_idx];
    let skip = match bone_override(&bone.name, mounted) {
        Some(shown) => !shown,
        None => should_skip_bone_with_chamber(
            &bone.name,
            muzzle_flash_active,
            ammo_count,
            anim.env.bullet_in_barrel,
            show_additional_mag,
        ),
    };
    let attached = mounted
        .iter()
        .find(|m| bone.name.eq_ignore_ascii_case(mount_bone(m.kind)))
        .and_then(|m| m.model.as_ref());
    let is_muzzle = bone.name.eq_ignore_ascii_case("muzzle_flash");
    let shell_idx = shell_bone_index(&bone.name);
    if skip && !is_muzzle && shell_idx.is_none() && attached.is_none() {
        return;
    }

    let tf = anim.sample_bone_idx_with_ads_constraint(bone_idx, &bone.name, ads);
    if tf.scale[0].abs() < 1e-4 || tf.scale[1].abs() < 1e-4 || tf.scale[2].abs() < 1e-4 {
        return;
    }

    let pivot_blk = to_horizon_pos(bone.pivot);

    draw.push();

    // Animated bone translation in Bedrock texels -> Horizon blocks
    if tf.position != [0.0, 0.0, 0.0] {
        draw.translate(to_horizon_pos(tf.position));
    }

    // Bind rotation first, then animated rotation around the bone's pivot (1:1 with TaCZ
    // `BedrockPart.translateAndRotateAndScale`: bind Z->Y->X, then additionalQuaternion Z->Y->X).
    let [bx, by, bz] = bone.bind_rotation;
    if bz.abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], bz, pivot_blk);
    }
    if by.abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], -by, pivot_blk);
    }
    if bx.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], -bx, pivot_blk);
    }
    let [tx, ty, tz] = tf.rotation;
    if tz.abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], tz, pivot_blk);
    }
    if ty.abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], -ty, pivot_blk);
    }
    if tx.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], -tx, pivot_blk);
    }

    // Animated scale around the bone's pivot
    if tf.scale != [1.0, 1.0, 1.0] {
        draw.translate(pivot_blk);
        draw.scale(tf.scale);
        draw.translate([-pivot_blk[0], -pivot_blk[1], -pivot_blk[2]]);
    }

    if is_muzzle {
        muzzle_out.muzzle = Some(draw.m.point(pivot_blk));
    }
    if let Some(sidx) = shell_idx {
        let p = draw.m.point(pivot_blk);
        if sidx == 0 {
            muzzle_out.shell = Some(p);
        }
        let pose = draw.m.mul(Mat::translation(pivot_blk)).0;
        if muzzle_out.shell_poses.len() <= sidx {
            muzzle_out.shell_poses.resize(sidx + 1, None);
        }
        muzzle_out.shell_poses[sidx] = Some(pose);
    }
    if skip {
        if let Some((attachment, sprite)) = attached {
            // Attachment models are authored around their mount point.
            draw.push();
            draw.translate(pivot_blk);
            let mount_entry = mounted
                .iter()
                .find(|m| bone.name.eq_ignore_ascii_case(mount_bone(m.kind)));
            if let Some(m) = mount_entry
                && m.adapter_y_offset.abs() > 1e-5
            {
                draw.translate([0.0, m.adapter_y_offset, 0.0]);
            }
            let beam = mount_entry.and_then(|m| m.beam);
            let pip_active = super::pip_scope::is_pip_enabled()
                && mount_entry.is_some_and(|m| m.lens_shade.is_some());
            // Single synchronized threshold (matches TaCZ `ads > 0.88`) so opaque `ocular` glass
            // and the PiP lens swap cleanly on the same frame with zero ghosting over the rifle.
            let aiming = ads >= 0.88;
            // Capture the active magnifying scope's lens circle straight from `draw.m` (O(1),
            // zero extra bone walk) so `hand_drawn` can composite the GPU PiP target + reticle.
            if aiming
                && pip_active
                && let Some(m) = mount_entry
                && let Some((mid, half)) = m.lens_shade
            {
                let p_mid = draw.m.point(mid);
                let p_edge = draw.m.point([mid[0] + half, mid[1], mid[2]]);
                if p_mid[2] < -1e-4 && p_edge[2] < -1e-4 {
                    let c = [p_mid[0] / -p_mid[2], p_mid[1] / -p_mid[2]];
                    let e = [p_edge[0] / -p_edge[2], p_edge[1] / -p_edge[2]];
                    let radius_ratio = (e[0] - c[0]).hypot(e[1] - c[1]) * 1.00;
                    if radius_ratio > 1e-4 {
                        muzzle_out.pip_lens = Some(super::pip_scope::PipLensCapture {
                            center_ratio: c,
                            radius_ratio,
                            lens_center_view: p_mid,
                            lens_edge_view: p_edge,
                            scope_mat: draw.m.0,
                        });
                    }
                }
            }
            let skip_pip_reticle = pip_active && aiming;
            for &root in &attachment.root_bones {
                draw_attachment_recursive(
                    draw,
                    attachment,
                    root,
                    sprite,
                    gun_tint,
                    aiming,
                    beam,
                    skip_pip_reticle,
                );
            }
            if aiming && !pip_active {
                for face in attachment.bones.iter().flat_map(|b| &b.faces) {
                    if face.dir == super::reticle::LENS_SHADE {
                        let thermal = mounted.iter().any(|m| m.thermal);
                        let glass = if thermal { super::THERMAL_SPRITE } else { super::LENS_SPRITE };
                        let _ = draw.quad(glass, face.corners, face.uv, 0xFFFFFF);
                    }
                }
            }
            draw.pop();
        }
        draw.pop();
        return;
    }

    let is_hand_mesh = bone.name.eq_ignore_ascii_case("lefthand_pos")
        || bone.name.eq_ignore_ascii_case("righthand_pos");
    let is_additional_mag = bone.name.eq_ignore_ascii_case("additional_magazine");
    let is_illuminated = ends_with_ignore_case(&bone.name, "_illuminated");

    if bone.name.eq_ignore_ascii_case("muzzle_flash") && muzzle_flash_active {
        let saved = draw.draw.light();
        draw.draw.set_light(fullbright_like(saved));
        let [px, py, pz] = pivot_blk;
        let r = match flash_real {
            Some(scale) => 0.6 * scale,
            None => 0.08,
        };
        let q1 = [
            [px - r, py + r, pz],
            [px - r, py - r, pz],
            [px + r, py - r, pz],
            [px + r, py + r, pz],
        ];
        if flash_real.is_some() {
            // Real gunpack flash texture: one camera-facing quad, untinted.
            let _ = draw.quad(flash_sprite, q1, [0.0, 0.0, 16.0, 16.0], 0xFFFFFF);
        } else {
            let q2 = [
                [px, py + r, pz - r],
                [px, py - r, pz - r],
                [px, py - r, pz + r],
                [px, py + r, pz + r],
            ];
            let _ = draw.quad(flash_sprite, q1, [0.0, 0.0, 16.0, 16.0], 0xFFEE88);
            let _ = draw.quad(flash_sprite, q2, [0.0, 0.0, 16.0, 16.0], 0xFFEE88);
        }
        draw.draw.set_light(saved);
    } else if is_hand_mesh {
        if let Some((skin, slim)) = hand_sprite {
            let left = bone.name.eq_ignore_ascii_case("lefthand_pos");
            draw_arm(draw, bone, skin, slim, left, gun_tint);
        }
    } else {
        let saved = if is_illuminated {
            let l = draw.draw.light();
            draw.draw.set_light(fullbright_like(l));
            Some(l)
        } else {
            None
        };
        let tint = if is_illuminated { 0xFFFFFF } else { gun_tint };
        let _ = draw.bone_faces(bone, gun_sprite, tint, false);
        if let Some(l) = saved {
            draw.draw.set_light(l);
        }
        if let Some(map) = text_show
            && let Some(entry) = map.get(&bone.name)
        {
            let label = entry.format_label(ammo_count, None);
            if !label.trim().is_empty() {
                let text_val = mod_api::Text::literal(label);
                let s = (entry.scale.max(0.1)) / 64.0;
                let glowing = entry.light.unwrap_or(0) >= 15;
                let prev_l = if let Some(light_lv) = entry.light
                    && !glowing
                {
                    let cur = draw.draw.light();
                    let b16 = (u32::from(light_lv.min(15)) * 16) << 8;
                    draw.draw.set_light((cur & 0x00FF) | b16);
                    Some(cur)
                } else {
                    None
                };
                draw.push();
                draw.translate(pivot_blk);
                draw.scale([s, -s, s]);
                let w = draw.draw.text_width(&text_val).unwrap_or(0.0);
                // Match `TextShowRender.java:64-68, 73` (`y = -9 / 2.0 = -4.5`, CENTER/RIGHT/LEFT align).
                let ax = match entry.align.as_deref() {
                    Some("right") => -w,
                    Some("left") => 0.0,
                    _ => -w * 0.5,
                };
                let _ = draw.draw.text(&text_val, [ax, -4.5], entry.color_rgb(), entry.shadow || glowing, None);
                draw.pop();
                if let Some(cur) = prev_l {
                    draw.draw.set_light(cur);
                }
            }
        }
        if is_additional_mag
            && let Some(mag_idx) = model.magazine_bone_idx
        {
            // TaCZ `BedrockGunModel$1.render`: render `magazine`'s geometry inside
            // `additional_magazine`'s transform during reload/inspect so dual-mag swaps work.
            let mag_piv = to_horizon_pos(model.bones[mag_idx].pivot);
            let delta = [
                pivot_blk[0] - mag_piv[0],
                pivot_blk[1] - mag_piv[1],
                pivot_blk[2] - mag_piv[2],
            ];
            draw.push();
            if delta[0].abs() > 1e-5 || delta[1].abs() > 1e-5 || delta[2].abs() > 1e-5 {
                draw.translate(delta);
            }
            draw_mag_clone_recursive(draw, model, mag_idx, ammo_count, gun_sprite, gun_tint);
            draw.pop();
        }
    }

    for &child_idx in &bone.children {
        draw_bone_recursive(
            draw,
            muzzle_out,
            model,
            child_idx,
            anim,
            ads,
            muzzle_flash_active,
            ammo_count,
            show_additional_mag,
            gun_sprite,
            gun_tint,
            hand_sprite,
            flash_sprite,
            flash_real,
            mounted,
            text_show,
        );
    }

    draw.pop();
}

fn draw_attachment_recursive(
    draw: &mut TrackedDraw<'_>,
    model: &BakedGeoModel,
    bone_idx: usize,
    sprite: &str,
    tint: u32,
    aiming: bool,
    beam: Option<(u32, f32)>,
    skip_pip_reticle: bool,
) {
    let bone = &model.bones[bone_idx];
    // Locators are never drawn, and a reticle only shows to an eye behind the sight.
    // When GPU PiP is active, the magnifying lens reticle is drawn on top in `hand_drawn`.
    if ends_with_ignore_case(&bone.name, "_view")
        || (super::reticle::is_division(&bone.name) && (!aiming || skip_pip_reticle))
    {
        return;
    }
    let pivot = to_horizon_pos(bone.pivot);
    let [bx, by, bz] = bone.bind_rotation;
    draw.push();
    if bz.abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], bz, pivot);
    }
    if by.abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], -by, pivot);
    }
    if bx.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], -bx, pivot);
    }
    if let Some((color, length)) = beam
        && bone.name.eq_ignore_ascii_case("laser_beam")
    {
        draw_laser(draw, pivot, color, length);
    }
    // From the hip the glass is its dark self; aiming hides `ocular*` so PiP shows cleanly.
    if !aiming || !super::reticle::is_lens(&bone.name) {
        let saved = ends_with_ignore_case(&bone.name, "_illuminated").then(|| draw.draw.light());
        if let Some(light) = saved {
            draw.draw.set_light(fullbright_like(light));
        }
        // With GPU PiP active, keep all opaque scope/receiver faces (`skip_behind_lens = false`)
        // so metal parts never become see-through during ADS entry or at the bezel corners.
        let _ = draw.bone_faces(
            bone,
            sprite,
            if saved.is_some() { 0xFFFFFF } else { tint },
            aiming && !skip_pip_reticle,
        );
        if let Some(light) = saved {
            draw.draw.set_light(light);
        }
    }
    for &child in &bone.children {
        draw_attachment_recursive(
            draw,
            model,
            child,
            sprite,
            tint,
            aiming,
            beam,
            skip_pip_reticle,
        );
    }
    draw.pop();
}

/// The visible laser beam: 4-sided hollow prism using TaCZ's default `0.008` block width.
fn draw_laser(draw: &mut TrackedDraw<'_>, [x, y, z]: [f32; 3], color: u32, length: f32) {
    const HALF: f32 = 0.004;
    let saved = draw.draw.light();
    draw.draw.set_light(fullbright_like(saved));
    let end = z - length;
    let uv = [0.0, 0.0, 16.0, 16.0];
    let sprite = super::LASER_SPRITE;
    let top = [[x - HALF, y + HALF, end], [x - HALF, y + HALF, z], [x + HALF, y + HALF, z], [x + HALF, y + HALF, end]];
    let bot = [[x + HALF, y - HALF, end], [x + HALF, y - HALF, z], [x - HALF, y - HALF, z], [x - HALF, y - HALF, end]];
    let left = [[x - HALF, y - HALF, end], [x - HALF, y - HALF, z], [x - HALF, y + HALF, z], [x - HALF, y + HALF, end]];
    let right = [[x + HALF, y + HALF, end], [x + HALF, y + HALF, z], [x + HALF, y - HALF, z], [x + HALF, y - HALF, end]];
    for quad in [top, bot, left, right] {
        let _ = draw.quad(sprite, quad, uv, color);
        let _ = draw.quad(sprite, [quad[3], quad[2], quad[1], quad[0]], uv, color);
    }
    draw.draw.set_light(saved);
}

/// Draws a hand bone's placeholder cube as the player's arm: base skin layer plus the sleeve overlay
/// using uniform vanilla `CubeDeformation(0.25)` (+0.25 texels along each face axis, no overhang).
fn draw_arm(
    draw: &mut TrackedDraw<'_>,
    bone: &BakedBone,
    skin: &str,
    slim: bool,
    left: bool,
    tint: u32,
) {
    let width = if slim { 3.0 } else { 4.0 };
    let (base, sleeve) = if left {
        ([32.0, 48.0], [48.0, 48.0])
    } else {
        ([40.0, 16.0], [40.0, 32.0])
    };
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for face in &bone.faces {
        for c in &face.corners {
            for i in 0..3 {
                min_p[i] = min_p[i].min(c[i]);
                max_p[i] = max_p[i].max(c[i]);
            }
        }
    }
    let centre = [
        (min_p[0] + max_p[0]) * 0.5,
        (min_p[1] + max_p[1]) * 0.5,
        (min_p[2] + max_p[2]) * 0.5,
    ];
    // Uniform vanilla sleeve inflation: +0.25 texels (1/64 block) on each axis.
    let deform_blk = 0.25 / 16.0;
    for (origin, inflate_blk) in [(base, 0.0f32), (sleeve, deform_blk)] {
        for face in &bone.faces {
            // Standard skin box layout, with the gun hand's flipped orientation: the fist is at the
            // grip and the sleeve runs back toward the camera.
            let mapped = match face.dir {
                "up" => "down",
                "down" => "up",
                "east" => "west",
                "west" => "east",
                other => other,
            };
            let Some(mut uv) = compute_face_uv(
                &BedrockUv::Box(origin),
                mapped,
                [width, 12.0, 4.0],
                false,
                64.0,
                64.0,
            ) else {
                continue;
            };
            if !matches!(face.dir, "up" | "down") {
                uv.swap(1, 3);
            }
            let mut corners = face.corners;
            if inflate_blk > 0.0 {
                for c in &mut corners {
                    for i in 0..3 {
                        let sign = if c[i] >= centre[i] { 1.0 } else { -1.0 };
                        c[i] += sign * inflate_blk;
                    }
                }
            }
            let shade = match face.dir {
                "up" => 1.0f32,
                "down" => 0.55,
                "north" | "south" => 0.82,
                "east" | "west" => 0.68,
                _ => 1.0,
            };
            let face_tint = {
                let r = ((((tint >> 16) & 0xFF) as f32) * shade).round() as u32;
                let g = ((((tint >> 8) & 0xFF) as f32) * shade).round() as u32;
                let b = (((tint & 0xFF) as f32) * shade).round() as u32;
                (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
            };
            let _ = draw.quad(skin, corners, uv, face_tint);
        }
    }
}

/// Positions and poses of marker bones found while drawing the first-person gun.
#[derive(Clone, Debug, Default)]
pub struct FpMarks {
    /// Unscaled view-space muzzle tip position (blocks, camera at origin looking down -Z).
    pub muzzle: Option<[f32; 3]>,
    /// Unscaled view-space primary `shell` bone position (blocks).
    pub shell: Option<[f32; 3]>,
    /// Captured column-major 4×4 hand-space poses (in shrunk `depth_scale` space) for `shell`,
    /// `shell1`, `shell2`, ... indexed by TaCZ's `popShellFrom(idx)`.
    pub shell_poses: Vec<Option<[f32; 16]>>,
    /// The uniform view-model depth scale used for this frame (`0.18` hipfire .. `0.28` ADS).
    pub depth_scale: f32,
    /// Active magnifying scope lens placement in hand view space for GPU PiP compositing.
    pub pip_lens: Option<super::pip_scope::PipLensCapture>,
}

/// Uniform scale of the view-model space. Keep it at 1: the hand pass clears depth, so walls never
/// cut the gun, while the game's view bob wraps our geometry from outside in full-size blocks and
/// would swing a shrunken model `1 / scale` times too far.
pub const VIEWMODEL_DEPTH_SCALE: f32 = 1.0;
pub const VIEWMODEL_ADS_DEPTH_SCALE: f32 = 1.0;

pub fn viewmodel_depth_scale(ads: f32) -> f32 {
    let a = ads.clamp(0.0, 1.0);
    VIEWMODEL_DEPTH_SCALE + (VIEWMODEL_ADS_DEPTH_SCALE - VIEWMODEL_DEPTH_SCALE) * a
}

/// Renders the baked Bedrock gun model in first-person view space using its exact TaCZ
/// `idle_view` / `iron_view` camera transform, `camera` bone animation, and uploaded UV texture.
#[allow(clippy::too_many_arguments)]
pub fn render_first_person_gun(
    raw_draw: &mut dyn BlockEntityDrawContext,
    model: &BakedGeoModel,
    anim: &GunAnimationStateContext,
    gun_sprite: Option<&str>,
    ads_progress: f32,
    ads_zoom: f32,
    recoil_kick: f32,
    recoil_pitch: f32,
    sway: WeaponSwayOutput,
    muzzle_flash_active: bool,
    muzzle_light_intensity: f32,
    ammo_count: u32,
    arm_skin: Option<(&str, bool)>,
    flash_tex: Option<(&str, f32)>,
    fov_scale: f32,
    mounted: &[Mounted],
    refit: Option<crate::client_render::gui::RefitCamera>,
    text_show: Option<&std::collections::HashMap<String, crate::client_render::display_data::TextShowEntry>>,
    scratch: &mut FpScratch,
) -> FpMarks {
    scratch.stack.clear();
    let ads = ads_progress.clamp(0.0, 1.0);
    let depth_scale = viewmodel_depth_scale(ads);
    let mut muzzle = FpMarks {
        depth_scale,
        ..FpMarks::default()
    };

    // Exact TaCZ camera positioning: idle_view / iron_view store the camera pose in model space,
    // so we apply the inverse view transform (plus animated `camera` bone) at 1:1 scale.
    let (idle_pos, idle_rot) = model
        .idle_view
        .unwrap_or(([-0.18, 0.75, 0.85], [0.0, 0.0, 0.0]));
    let (iron_pos, iron_rot) = model
        .iron_view
        .unwrap_or(([0.0, 0.70, 0.75], [0.0, 0.0, 0.0]));
    let (iron_pos, iron_rot) = match scope_view(model, mounted) {
        Some((pos, rot)) => (pos, rot),
        None => (iron_pos, iron_rot),
    };

    let hip_drop: f32 = mounted.iter().map(|m| m.hip_drop).sum();
    // Quaternion SLERP for view rotations (`MathUtil.applyMatrixLerp` in `FirstPersonRenderGunEvent.java:204,218-219`).
    let view_pos = lerp3(idle_pos, iron_pos, ads);
    let view_rot = slerp_euler_zyx_deg(idle_rot, iron_rot, ads);
    // The refit screen looks at the gun from the model's own cameras.
    let refit_w = refit.as_ref().map_or(0.0, |c| c.weight.clamp(0.0, 1.0));
    let (view_pos, view_rot) = match refit {
        Some(cam) => {
            let of = |slot: Option<crate::gunpack::item_data::AttachmentType>| {
                let name = slot.and_then(|s| serde_json::to_value(s).ok()?.as_str().map(|n| format!("refit_{n}_view")));
                let find = |n: &str| model.refit_views.iter().find(|v| v.0 == n).map(|v| v.1);
                name.and_then(|n| find(&n)).or_else(|| find("refit_view")).unwrap_or((view_pos, view_rot))
            };
            let ((a_pos, a_rot), (b_pos, b_rot)) = (of(cam.from), of(cam.to));
            let (pos, rot) = (lerp3(a_pos, b_pos, cam.progress), slerp_euler_zyx_deg(a_rot, b_rot, cam.progress));
            (lerp3(view_pos, pos, cam.weight), slerp_euler_zyx_deg(view_rot, rot, cam.weight))
        }
        None => (view_pos, view_rot),
    };
    // Match `FirstPersonRenderGunEvent.java:220-221`: apply `hip_drop * (1 - ads)` AFTER refit lerp.
    let view_pos = [view_pos[0], view_pos[1] + hip_drop * (1.0 - ads), view_pos[2]];

    let live_motion = 1.0 - refit_w;
    // Match `AnimateGeoItemRenderer.java:131-165`: `camera` bone only binds rotation (never position).
    let cam_tf = anim.sample_bone("camera");
    let cam_rot_scale = ((1.0 - ads) + ads / ads_zoom.max(1.0).sqrt()) * live_motion;
    let total_rot = [
        view_rot[0] + cam_tf.rotation[0] * cam_rot_scale,
        view_rot[1] + cam_tf.rotation[1] * cam_rot_scale,
        view_rot[2] + cam_tf.rotation[2] * cam_rot_scale,
    ];

    // Brief warm muzzle-flash illumination on the weapon model (55 ms window, 1:1 with TaCZ).
    let flash_k = muzzle_light_intensity.clamp(0.0, 1.0);
    let saved_light = if flash_k > 0.01 {
        let orig = raw_draw.light();
        raw_draw.set_light(boost_muzzle_light(orig, flash_k));
        Some(orig)
    } else {
        None
    };
    let gun_tint = if flash_k > 0.01 {
        let g = (255.0 - 10.0 * flash_k).round().clamp(0.0, 255.0) as u32;
        let b = (255.0 - 28.0 * flash_k).round().clamp(0.0, 255.0) as u32;
        (0xFF << 16) | (g << 8) | b
    } else {
        0xFFFFFF
    };

    // `pip_hand_drawn` projects `lens_center_view` / `lens_edge_view` / reticle quads through
    // Horizon's exact `HandDrawn::view_proj` (`hand_projection * frame.bob * view`), so `root_m`
    // stays strictly in hand view space with zero manually guessed `bob_view` matrix.
    let mut root_m = Mat::IDENTITY;
    let _ = scratch.view_bob;
    raw_draw.push();

    // The game has already turned the hands by its own lag (`Rx(x) * Ry(y)` in Horizon's
    // `first_person::Sway::to_world`). Always cancel 100% of it during live gameplay (not just at
    // hipfire): otherwise while aiming (`ads -> 1`), the 3D scope housing kept 92% of the game's
    // lag while `root_m` (used to project the GPU PiP lens & reticle) started from IDENTITY, causing
    // the circular lens + reticle to visibly separate from the black 3D scope tube on all scopes.
    let lag_scale = live_motion;
    raw_draw.rotate_about([0.0, 1.0, 0.0], -sway.game_lag_deg[1] * lag_scale, [0.0, 0.0, 0.0]);
    raw_draw.rotate_about([1.0, 0.0, 0.0], -sway.game_lag_deg[0] * lag_scale, [0.0, 0.0, 0.0]);

    // Weapon inertia and recoil kick in view space.
    let recoil_ads_scale = (1.0 - ads * 0.45) * live_motion;
    let sway_t = [
        sway.translation[0] * depth_scale * live_motion,
        sway.translation[1] * depth_scale * live_motion,
        sway.translation[2] * depth_scale * live_motion + recoil_kick * 0.045 * recoil_ads_scale,
    ];
    root_m = root_m.mul(Mat::translation(sway_t));
    raw_draw.translate(sway_t);
    root_m = root_m.mul(Mat::rotation([0.0, 1.0, 0.0], sway.rotation_deg[1] * live_motion));
    raw_draw.rotate_about([0.0, 1.0, 0.0], sway.rotation_deg[1] * live_motion, [0.0, 0.0, 0.0]);
    let total_pitch = sway.rotation_deg[0] * live_motion + recoil_pitch * 1.6 * recoil_ads_scale;
    root_m = root_m.mul(Mat::rotation([1.0, 0.0, 0.0], total_pitch));
    raw_draw.rotate_about([1.0, 0.0, 0.0], total_pitch, [0.0, 0.0, 0.0]);

    root_m = root_m.mul(Mat::scaling([depth_scale, depth_scale, depth_scale]));
    raw_draw.scale([depth_scale, depth_scale, depth_scale]);
    if (fov_scale - 1.0).abs() > 1e-4 {
        root_m = root_m.mul(Mat::scaling([fov_scale, fov_scale, 1.0]));
        raw_draw.scale([fov_scale, fov_scale, 1.0]);
    }

    // Inverse of (view_rot + camera_anim_rot): inverse of Rz(+rz)*Ry(-ry)*Rx(-rx) is Rx(+rx)*Ry(+ry)*Rz(-rz)
    if total_rot[0].abs() > 1e-4 {
        root_m = root_m.mul(Mat::rotation([1.0, 0.0, 0.0], total_rot[0]));
        raw_draw.rotate_about([1.0, 0.0, 0.0], total_rot[0], [0.0, 0.0, 0.0]);
    }
    if total_rot[1].abs() > 1e-4 {
        root_m = root_m.mul(Mat::rotation([0.0, 1.0, 0.0], total_rot[1]));
        raw_draw.rotate_about([0.0, 1.0, 0.0], total_rot[1], [0.0, 0.0, 0.0]);
    }
    if total_rot[2].abs() > 1e-4 {
        root_m = root_m.mul(Mat::rotation([0.0, 0.0, 1.0], -total_rot[2]));
        raw_draw.rotate_about([0.0, 0.0, 1.0], -total_rot[2], [0.0, 0.0, 0.0]);
    }

    // Move model so `view_pos` sits at camera origin (0, 0, 0) (`camera` bone is rotation-only).
    let origin_t = [-view_pos[0], -view_pos[1], -view_pos[2]];
    root_m = root_m.mul(Mat::translation(origin_t));
    raw_draw.translate(origin_t);

    // Apply `constraint` bone transform correction (`FirstPersonRenderGunEvent.java:343-418`, `P2-C3`).
    if ads > 0.001
        && let Some(c_corr) = evaluate_constraint_transform(model, anim, ads)
    {
        if c_corr.pivot_rot_deg[0].abs() > 1e-4
            || c_corr.pivot_rot_deg[1].abs() > 1e-4
            || c_corr.pivot_rot_deg[2].abs() > 1e-4
        {
            let p = c_corr.animated_pivot;
            if c_corr.pivot_rot_deg[0].abs() > 1e-4 {
                root_m = root_m.mul(Mat::translation(p)).mul(Mat::rotation([1.0, 0.0, 0.0], c_corr.pivot_rot_deg[0])).mul(Mat::translation([-p[0], -p[1], -p[2]]));
                raw_draw.rotate_about([1.0, 0.0, 0.0], c_corr.pivot_rot_deg[0], p);
            }
            if c_corr.pivot_rot_deg[1].abs() > 1e-4 {
                root_m = root_m.mul(Mat::translation(p)).mul(Mat::rotation([0.0, 1.0, 0.0], c_corr.pivot_rot_deg[1])).mul(Mat::translation([-p[0], -p[1], -p[2]]));
                raw_draw.rotate_about([0.0, 1.0, 0.0], c_corr.pivot_rot_deg[1], p);
            }
            if c_corr.pivot_rot_deg[2].abs() > 1e-4 {
                root_m = root_m.mul(Mat::translation(p)).mul(Mat::rotation([0.0, 0.0, 1.0], c_corr.pivot_rot_deg[2])).mul(Mat::translation([-p[0], -p[1], -p[2]]));
                raw_draw.rotate_about([0.0, 0.0, 1.0], c_corr.pivot_rot_deg[2], p);
            }
        }
        if c_corr.translation_corr != [0.0, 0.0, 0.0] {
            root_m = root_m.mul(Mat::translation(c_corr.translation_corr));
            raw_draw.translate(c_corr.translation_corr);
        }
    }

    let (flash_sprite, flash_real) = match flash_tex {
        Some((name, scale)) => (name, Some(scale)),
        None => ("block/white_concrete", None),
    };
    let hand_sprite = arm_skin;
    let active_sprite = gun_sprite.unwrap_or("block/white_concrete");
    // Match `BedrockGunModel.java:444`: `additional_magazine` visibility is driven by the
    // animation channel itself, not gated to reload/inspect states.
    let show_additional_mag = anim.has_bone_anim("additional_magazine");

    let mut tracked = TrackedDraw {
        draw: raw_draw,
        m: root_m,
        stack: &mut scratch.stack,
    };
    for &root_idx in &model.root_bones {
        draw_bone_recursive(
            &mut tracked,
            &mut muzzle,
            model,
            root_idx,
            anim,
            ads,
            muzzle_flash_active,
            ammo_count,
            show_additional_mag,
            active_sprite,
            gun_tint,
            hand_sprite,
            flash_sprite,
            flash_real,
            mounted,
            text_show,
        );
    }

    tracked.draw.pop();
    if let Some(orig) = saved_light {
        tracked.draw.set_light(orig);
    }
    // Unscale recorded view-space markers back out of the uniform depth shrink so world-space
    // tracers, ejected shells, and world-space muzzle FX spawn at true camera distance.
    let inv_depth = 1.0 / depth_scale;
    if let Some(m) = &mut muzzle.muzzle {
        m[0] *= inv_depth;
        m[1] *= inv_depth;
        m[2] *= inv_depth;
    }
    if let Some(s) = &mut muzzle.shell {
        s[0] *= inv_depth;
        s[1] *= inv_depth;
        s[2] *= inv_depth;
    }
    muzzle
}

/// Draws particle billboards (view space of the shrunk view model, camera at the origin looking
/// down -z). Particle positions, sizes and speeds are simulated in unscaled space and drawn
/// under the same uniform shrink as the gun.
pub fn draw_particles(
    draw: &mut dyn BlockEntityDrawContext,
    billboards: &[super::particles::Billboard],
    defs: &[super::particles::ParticleDef],
    sprites: &std::collections::HashMap<(usize, usize), (String, f32, f32)>,
) {
    draw.push();
    draw.scale([VIEWMODEL_DEPTH_SCALE, VIEWMODEL_DEPTH_SCALE, VIEWMODEL_DEPTH_SCALE]);
    draw_particles_unscaled(draw, billboards, defs, sprites);
    draw.pop();
}

fn draw_particles_unscaled(
    draw: &mut dyn BlockEntityDrawContext,
    billboards: &[super::particles::Billboard],
    defs: &[super::particles::ParticleDef],
    sprites: &std::collections::HashMap<(usize, usize), (String, f32, f32)>,
) {
    for b in billboards {
        let Some(def) = defs.get(b.def) else { continue };
        let a = b.rgba[3];
        let level = if a >= 0.8 {
            0
        } else if a >= 0.45 {
            1
        } else if a >= 0.15 {
            2
        } else {
            continue;
        };
        let Some((sprite, _w, _h)) = sprites.get(&(b.def, level)) else { continue };
        if sprite.is_empty() {
            continue;
        }
        // Snowstorm billboard `size` is already half-extents (matching SBM BillboardHelper).
        let (hw, hh) = (b.width, b.height);
        let (sn, cs) = b.rot.to_radians().sin_cos();
        let rot = |x: f32, y: f32| [b.pos[0] + x * cs - y * sn, b.pos[1] + x * sn + y * cs, b.pos[2]];
        let corners = [rot(-hw, hh), rot(-hw, -hh), rot(hw, -hh), rot(hw, hh)];
        let (tw, th) = (def.tex_w as f32, def.tex_h as f32);
        let uv = [
            b.uv[0] / tw * 16.0,
            b.uv[1] / th * 16.0,
            b.uv[2] / tw * 16.0,
            b.uv[3] / th * 16.0,
        ];
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
        let tint = (c(b.rgba[0]) << 16) | (c(b.rgba[1]) << 8) | c(b.rgba[2]);
        let _ = draw.quad(sprite, corners, uv, tint);
    }
}

/// Result of evaluating a firearm's `constraint` bone path
/// (`FirstPersonRenderGunEvent.java:343-418`, `FirstPersonConstraintMath.java:12-20`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConstraintTransform {
    pub animated_pivot: [f32; 3],
    pub translation_corr: [f32; 3],
    pub pivot_rot_deg: [f32; 3],
}

/// Walks the `constraint` bone chain from root down to `"constraint"` and computes the
/// ADS stabilization correction matching `FirstPersonRenderGunEvent.java:343-418`.
pub fn evaluate_constraint_transform(
    model: &BakedGeoModel,
    anim: &GunAnimationStateContext,
    weight: f32,
) -> Option<ConstraintTransform> {
    if weight.abs() < 1e-5 {
        return None;
    }
    let c_idx = model
        .bones
        .iter()
        .position(|b| b.name.eq_ignore_ascii_case("constraint"))?;
    let mut path = Vec::new();
    let mut cur = Some(c_idx);
    while let Some(idx) = cur {
        path.push(idx);
        cur = model.bones[idx].parent_idx;
    }
    path.reverse();

    let c_tf = anim.sample_bone_idx_with_ads_constraint(c_idx, "constraint", 0.0);
    // `ConstraintTranslateListener.java:15-28` & `ConstraintRotateListener.java:20-34`.
    let t_const = [
        c_tf.position[0].abs(),
        c_tf.position[1].abs(),
        c_tf.position[2].abs(),
    ];
    let r_const = [
        c_tf.rotation[0].abs(),
        c_tf.rotation[1].abs(),
        c_tf.rotation[2].abs(),
    ];

    let mut m_anim = Mat::IDENTITY;
    let mut m_orig = Mat::IDENTITY;
    let mut rot_anim_deg = [0.0f32; 3];
    let mut rot_orig_deg = [0.0f32; 3];

    for (pos_in_path, &idx) in path.iter().enumerate() {
        let bone = &model.bones[idx];
        let is_leaf = pos_in_path + 1 == path.len();
        let pivot_blk = to_horizon_pos(bone.pivot);
        if !is_leaf {
            let tf = anim.sample_bone_idx_with_ads_constraint(idx, &bone.name, 0.0);
            let t_blk = to_horizon_pos(tf.position);
            m_anim = m_anim.mul(Mat::translation(t_blk));
            for k in 0..3 {
                rot_anim_deg[k] += tf.rotation[k];
            }
        }
        m_anim = m_anim.mul(Mat::translation(pivot_blk));
        m_orig = m_orig.mul(Mat::translation(pivot_blk));
        if !is_leaf {
            let tf = anim.sample_bone_idx_with_ads_constraint(idx, &bone.name, 0.0);
            m_anim = m_anim
                .mul(Mat::rotation([0.0, 0.0, 1.0], tf.rotation[2]))
                .mul(Mat::rotation([0.0, 1.0, 0.0], -tf.rotation[1]))
                .mul(Mat::rotation([1.0, 0.0, 0.0], -tf.rotation[0]));
        }
        let [bx, by, bz] = bone.bind_rotation;
        let bind_m = Mat::rotation([0.0, 0.0, 1.0], bz)
            .mul(Mat::rotation([0.0, 1.0, 0.0], -by))
            .mul(Mat::rotation([1.0, 0.0, 0.0], -bx));
        m_anim = m_anim.mul(bind_m);
        m_orig = m_orig.mul(bind_m);
        for k in 0..3 {
            rot_anim_deg[k] += bone.bind_rotation[k];
            rot_orig_deg[k] += bone.bind_rotation[k];
        }
    }

    let animated = [m_anim.0[12], m_anim.0[13], m_anim.0[14]];
    let origin = [m_orig.0[12], m_orig.0[13], m_orig.0[14]];
    // `FirstPersonConstraintMath.java:18`: `(origin - animated) * (1 - constraint) * weight`.
    let translation_corr = [
        (origin[0] - animated[0]) * (1.0 - t_const[0]) * weight,
        (origin[1] - animated[1]) * (1.0 - t_const[1]) * weight,
        (origin[2] - animated[2]) * (1.0 - t_const[2]) * weight,
    ];
    // `FirstPersonRenderGunEvent.java:405-410`: `(rot_anim - rot_orig) * (constraint_rot - 1) * weight`.
    let pivot_rot_deg = [
        -(rot_anim_deg[0] - rot_orig_deg[0]) * (r_const[0] - 1.0) * weight,
        -(rot_anim_deg[1] - rot_orig_deg[1]) * (r_const[1] - 1.0) * weight,
        (rot_anim_deg[2] - rot_orig_deg[2]) * (r_const[2] - 1.0) * weight,
    ];

    Some(ConstraintTransform {
        animated_pivot: animated,
        translation_corr,
        pivot_rot_deg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_transform_cancels_root_motion_when_unconstrained_is_zero() {
        use crate::client_render::animation::parse_bedrock_animations;
        use crate::client_render::bedrock_geo::BakedBone;
        let model = BakedGeoModel {
            bones: vec![
                BakedBone {
                    name: "root".into(),
                    parent_idx: None,
                    pivot: [0.0, 0.0, 0.0],
                    bind_rotation: [0.0, 0.0, 0.0],
                    faces: Vec::new(),
                    part: None,
                    part_aim: None,
                    bounds: None,
                    children: vec![1],
                },
                BakedBone {
                    name: "constraint".into(),
                    parent_idx: Some(0),
                    pivot: [0.0, 8.0, 0.0],
                    bind_rotation: [0.0, 0.0, 0.0],
                    faces: Vec::new(),
                    part: None,
                    part_aim: None,
                    bounds: None,
                    children: Vec::new(),
                },
            ],
            root_bones: vec![0],
            ..BakedGeoModel::default()
        };
        let anims = parse_bedrock_animations(
            r#"{
                "format_version": "1.8.0",
                "animations": {
                    "static_idle": {
                        "loop": true,
                        "bones": {
                            "root": { "position": [1.6, 0.0, 0.0] },
                            "constraint": { "position": [0.0, 0.0, 0.0] }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut fsm = GunAnimationStateContext::default();
        fsm.set_clips(anims, None);
        let c = evaluate_constraint_transform(&model, &fsm, 1.0).unwrap();
        // `to_horizon_pos([1.6, 0, 0]) = [-0.1, 0, 0]`, so correction is `+0.1` to cancel it out.
        assert!((c.translation_corr[0] - 0.1).abs() < 1e-4, "corr={:?}", c.translation_corr);
    }

    #[test]
    fn view_model_is_not_shrunk_so_the_view_bob_stays_in_proportion() {
        assert_eq!(viewmodel_depth_scale(0.0), 1.0);
        assert_eq!(viewmodel_depth_scale(1.0), 1.0);
    }

    #[test]
    fn game_lag_cancellation_aligns_pip_root_with_3d_scope() {
        // Horizon pre-rotates hand space by Rx(lag_x) * Ry(lag_y); cancelling Ry(-lag_y) * Rx(-lag_x)
        // restores IDENTITY so `root_m` (PiP projection) matches `raw_draw` (3D scope housing).
        let (lx, ly) = (3.5_f32, -6.2_f32);
        let horizon_pre = Mat::rotation([1.0, 0.0, 0.0], lx).mul(Mat::rotation([0.0, 1.0, 0.0], ly));
        let cancel = Mat::rotation([0.0, 1.0, 0.0], -ly).mul(Mat::rotation([1.0, 0.0, 0.0], -lx));
        let net = horizon_pre.mul(cancel);
        for (i, v) in net.0.iter().enumerate() {
            let expected = if i % 5 == 0 { 1.0 } else { 0.0 };
            assert!((v - expected).abs() < 1e-4, "matrix[{i}] = {v}, expected {expected}");
        }
    }

    #[test]
    fn hand_fov_scale_ignores_world_fov_and_follows_model_fov() {
        use crate::hand_fov_scale;
        // A gun authored for 60 degrees at the hand FOV (70) is scaled by tan(35)/tan(30).
        let s = hand_fov_scale(Some((60.0, 45.0)), 0.0);
        assert!((s - (35f32.to_radians().tan() / 30f32.to_radians().tan())).abs() < 1e-5);
        // Aiming lerps toward `zoom_model_fov`.
        assert!(hand_fov_scale(Some((60.0, 45.0)), 1.0) > s);
        // No display data -> default 60.
        assert!((hand_fov_scale(None, 0.0) - s).abs() < 1e-5);
    }
}
