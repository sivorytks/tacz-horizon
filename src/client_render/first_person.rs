//! First-person Bedrock firearm renderer via `BlockEntityDrawContext` inside `Hooks::render_hand`.

use mod_api::BlockEntityDrawContext;

use super::anim_fsm::GunAnimationStateContext;
use super::bedrock_geo::{BakedBone, BakedGeoModel, BedrockUv, compute_face_uv, to_horizon_pos};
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

/// The first-person draw context plus a mirrored pose matrix.
struct TrackedDraw<'a> {
    draw: &'a mut dyn BlockEntityDrawContext,
    m: Mat,
    stack: Vec<Mat>,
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
    let lower = name.to_ascii_lowercase();
    if lower == "shell" {
        Some(0)
    } else if let Some(rest) = lower.strip_prefix("shell") {
        rest.parse::<usize>().ok()
    } else {
        None
    }
}

pub(crate) fn should_skip_bone(
    name: &str,
    muzzle_flash_active: bool,
    ammo_count: u32,
    is_reloading: bool,
) -> bool {
    if shell_bone_index(name).is_some() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "camera"
            | "views"
            | "view"
            | "idle_view"
            | "iron_view"
            | "scope_view"
            | "refit_view"
            | "positioning"
            | "fixed"
            | "ground"
            | "thirdperson_hand"
            | "constraint"
            | "stock_pos"
            | "muzzle_pos"
            | "scope_pos"
            | "grip_pos"
            | "laser_pos"
    ) {
        return true;
    }
    if lower.starts_with("refit_") && lower.ends_with("_view") {
        return true;
    }
    // Hide uninstalled attachment/extended-mag bones by default (TaCZ conventions).
    if matches!(
        lower.as_str(),
        "mag_extended_1"
            | "mag_extended_2"
            | "mag_extended_3"
            | "mag_extended_4"
            | "extend_magazine"
            | "mount"
            | "sight_folded"
            | "iron_sight_folded"
            | "handguard_tactical"
            | "handguard_tac"
            | "oem_stock_heavy"
            | "oem_stock_light"
            | "ar_stock_adapter"
    ) {
        return true;
    }
    if lower == "muzzle_flash" && !muzzle_flash_active {
        return true;
    }
    if matches!(
        lower.as_str(),
        "bullet_in_barrel" | "bullet_in_mag" | "bullet" | "bullet2"
    ) && ammo_count == 0
    {
        return true;
    }
    if lower == "additional_magazine" && !is_reloading {
        return true;
    }
    false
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
    for face in &bone.faces {
        let _ = draw.quad(gun_sprite, face.corners, face.uv, gun_tint);
    }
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
) {
    let bone = &model.bones[bone_idx];
    let skip = should_skip_bone(&bone.name, muzzle_flash_active, ammo_count, show_additional_mag);
    let is_muzzle = bone.name.eq_ignore_ascii_case("muzzle_flash");
    let shell_idx = shell_bone_index(&bone.name);
    if skip && !is_muzzle && shell_idx.is_none() {
        return;
    }

    let tf = anim.sample_bone_with_ads_constraint(&bone.name, ads);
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
        draw.pop();
        return;
    }

    let is_hand_mesh = bone.name.eq_ignore_ascii_case("lefthand_pos")
        || bone.name.eq_ignore_ascii_case("righthand_pos");
    let is_additional_mag = bone.name.eq_ignore_ascii_case("additional_magazine");
    let is_illuminated = bone.name.to_ascii_lowercase().ends_with("_illuminated");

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
        for face in &bone.faces {
            let _ = draw.quad(gun_sprite, face.corners, face.uv, tint);
        }
        if let Some(l) = saved {
            draw.draw.set_light(l);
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
        );
    }

    draw.pop();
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
            let _ = draw.quad(skin, corners, uv, tint);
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
}

/// Uniform scale of the hipfire view-model space (see `render_first_person_gun`). A vertex at
/// `z = -1.6` blocks lands at `-0.29` blocks, in front of any wall the player can stand against
/// (the player's collision box keeps the eye at least 0.3 blocks from a block face).
pub const VIEWMODEL_DEPTH_SCALE: f32 = 0.18;

/// Slightly larger uniform depth scale while aiming down sights (`ads = 1.0`) so close rear
/// receiver faces (e.g. AK-47 dust cover at `z = -0.19`) stay safely beyond the `0.05` near clip
/// plane (`0.19 * 0.28 = 0.0532 > 0.05`) without clipping walls.
pub const VIEWMODEL_ADS_DEPTH_SCALE: f32 = 0.28;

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
) -> FpMarks {
    let mut tracked = TrackedDraw { draw: raw_draw, m: Mat::IDENTITY, stack: Vec::new() };
    let draw = &mut tracked;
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

    let view_pos = lerp3(idle_pos, iron_pos, ads);
    let view_rot = lerp3(idle_rot, iron_rot, ads);

    let cam_tf = anim.sample_bone("camera");
    let cam_pos = to_horizon_pos(cam_tf.position);
    let cam_rot_scale = ((1.0 - ads) + ads / ads_zoom.max(1.0).sqrt()).clamp(0.25, 1.0);
    let total_rot = [
        view_rot[0] + cam_tf.rotation[0] * cam_rot_scale,
        view_rot[1] + cam_tf.rotation[1] * cam_rot_scale,
        view_rot[2] + cam_tf.rotation[2] * cam_rot_scale,
    ];

    // Brief warm muzzle-flash illumination on the weapon model (55 ms window, 1:1 with TaCZ).
    let flash_k = muzzle_light_intensity.clamp(0.0, 1.0);
    let saved_light = if flash_k > 0.01 {
        let orig = draw.draw.light();
        draw.draw.set_light(boost_muzzle_light(orig, flash_k));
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

    draw.push();

    // Procedural mouse-turn inertia, strafe roll, jump sway, and weapon recoil kick in view space.
    let recoil_ads_scale = 1.0 - ads * 0.45;
    draw.translate([
        sway.translation[0],
        sway.translation[1],
        sway.translation[2] + recoil_kick * 0.045 * recoil_ads_scale,
    ]);
    if sway.rotation_deg[1].abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], sway.rotation_deg[1], [0.0, 0.0, 0.0]);
    }
    let total_pitch = sway.rotation_deg[0] + recoil_pitch * 1.6 * recoil_ads_scale;
    if total_pitch.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], total_pitch, [0.0, 0.0, 0.0]);
    }
    if sway.rotation_deg[2].abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], sway.rotation_deg[2], [0.0, 0.0, 0.0]);
    }

    // The whole view model is drawn in a uniformly shrunk space: its projection on screen is
    // unchanged, but every vertex sits within a few centimetres of the eye, closer than any
    // world block can be, so walls never cut the hands or the gun (TaCZ clears the depth buffer).
    draw.scale([depth_scale, depth_scale, depth_scale]);
    if (fov_scale - 1.0).abs() > 1e-4 {
        draw.scale([fov_scale, fov_scale, 1.0]);
    }

    // Inverse of (view_rot + camera_anim_rot): inverse of Rz(+rz)*Ry(-ry)*Rx(-rx) is Rx(+rx)*Ry(+ry)*Rz(-rz)
    if total_rot[0].abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], total_rot[0], [0.0, 0.0, 0.0]);
    }
    if total_rot[1].abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], total_rot[1], [0.0, 0.0, 0.0]);
    }
    if total_rot[2].abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], -total_rot[2], [0.0, 0.0, 0.0]);
    }

    // Move model so `view_pos + cam_pos` sits at camera origin (0, 0, 0)
    draw.translate([
        -view_pos[0] - cam_pos[0],
        -view_pos[1] - cam_pos[1],
        -view_pos[2] - cam_pos[2],
    ]);

    let probe = [[0.0; 3]; 4];
    let fallback_flash = if draw.quad("block/white_concrete", probe, [0.0, 0.0, 16.0, 16.0], 0xFFFFFF) {
        "block/white_concrete"
    } else {
        "block/snow"
    };
    let (flash_sprite, flash_real) = match flash_tex {
        Some((name, scale)) => (name, Some(scale)),
        None => (fallback_flash, None),
    };
    let hand_sprite = arm_skin;
    let active_sprite = gun_sprite.unwrap_or(fallback_flash);
    let show_additional_mag =
        (anim.is_reloading() || anim.is_inspecting()) && anim.has_bone_anim("additional_magazine");

    for &root_idx in &model.root_bones {
        draw_bone_recursive(
            draw,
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
        );
    }

    draw.pop();
    if let Some(orig) = saved_light {
        draw.draw.set_light(orig);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_scale_keeps_projection_and_stays_in_front_of_walls() {
        let m = Mat::scaling([VIEWMODEL_DEPTH_SCALE; 3]);
        let far = [0.12_f32, -0.2, -1.6];
        let p = m.point(far);
        // The screen projection (x/z, y/z) is unchanged...
        assert!((p[0] / p[2] - far[0] / far[2]).abs() < 1e-6);
        assert!((p[1] / p[2] - far[1] / far[2]).abs() < 1e-6);
        // ...but the longest barrel is nearer than a wall the player can touch (0.3 blocks),
        assert!(-p[2] < 0.30);
        // and the closest sleeve (0.3 blocks in front of the camera) stays beyond the near plane.
        let near = m.point([0.0, 0.0, -0.3]);
        assert!(-near[2] > 0.05);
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
