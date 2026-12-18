//! First-person Bedrock firearm renderer via `BlockEntityDrawContext` inside `Hooks::render_hand`.

use mod_api::BlockEntityDrawContext;

use super::anim_fsm::GunAnimationStateContext;
use super::bedrock_geo::{BakedBone, BakedGeoModel, BedrockUv, compute_face_uv, to_horizon_pos};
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

fn should_skip_bone(
    name: &str,
    muzzle_flash_active: bool,
    ammo_count: u32,
    is_reloading: bool,
) -> bool {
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
            | "shell"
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

#[allow(clippy::too_many_arguments)]
fn draw_bone_recursive(
    draw: &mut TrackedDraw<'_>,
    muzzle_out: &mut FpMarks,
    model: &BakedGeoModel,
    bone_idx: usize,
    anim: &GunAnimationStateContext,
    muzzle_flash_active: bool,
    ammo_count: u32,
    is_reloading: bool,
    gun_sprite: &str,
    hand_sprite: Option<(&str, bool)>,
    flash_sprite: &str,
    flash_real: Option<f32>,
) {
    let bone = &model.bones[bone_idx];
    let skip = should_skip_bone(&bone.name, muzzle_flash_active, ammo_count, is_reloading);
    let is_muzzle = bone.name.eq_ignore_ascii_case("muzzle_flash");
    let is_shell = bone.name.eq_ignore_ascii_case("shell");
    if skip && !is_muzzle && !is_shell {
        return;
    }

    let tf = anim.sample_bone(&bone.name);
    if tf.scale[0].abs() < 1e-4 || tf.scale[1].abs() < 1e-4 || tf.scale[2].abs() < 1e-4 {
        return;
    }

    let pivot_blk = to_horizon_pos(bone.pivot);

    draw.push();

    // Animated bone translation in Bedrock texels -> Horizon blocks
    if tf.position != [0.0, 0.0, 0.0] {
        draw.translate(to_horizon_pos(tf.position));
    }

    // Bind rotation + animated rotation around the bone's pivot (Bedrock Z -> Y -> X in Horizon frame)
    let rx = bone.bind_rotation[0] + tf.rotation[0];
    let ry = bone.bind_rotation[1] + tf.rotation[1];
    let rz = bone.bind_rotation[2] + tf.rotation[2];
    if rz.abs() > 1e-4 {
        draw.rotate_about([0.0, 0.0, 1.0], rz, pivot_blk);
    }
    if ry.abs() > 1e-4 {
        draw.rotate_about([0.0, 1.0, 0.0], -ry, pivot_blk);
    }
    if rx.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], -rx, pivot_blk);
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
    if is_shell {
        muzzle_out.shell = Some(draw.m.point(pivot_blk));
    }
    if skip {
        draw.pop();
        return;
    }

    let is_hand_mesh = bone.name.eq_ignore_ascii_case("lefthand_pos")
        || bone.name.eq_ignore_ascii_case("righthand_pos");

    if bone.name.eq_ignore_ascii_case("muzzle_flash") && muzzle_flash_active {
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
    } else if is_hand_mesh {
        if let Some((skin, slim)) = hand_sprite {
            let left = bone.name.eq_ignore_ascii_case("lefthand_pos");
            draw_arm(draw, bone, skin, slim, left);
        }
    } else {
        for face in &bone.faces {
            let _ = draw.quad(gun_sprite, face.corners, face.uv, 0xFFFFFF);
        }
    }

    for &child_idx in &bone.children {
        draw_bone_recursive(
            draw,
            muzzle_out,
            model,
            child_idx,
            anim,
            muzzle_flash_active,
            ammo_count,
            is_reloading,
            gun_sprite,
            hand_sprite,
            flash_sprite,
            flash_real,
        );
    }

    draw.pop();
}

/// Draws a hand bone's placeholder cube as the player's arm: base skin layer plus the sleeve overlay.
fn draw_arm(draw: &mut TrackedDraw<'_>, bone: &BakedBone, skin: &str, slim: bool, left: bool) {
    let width = if slim { 3.0 } else { 4.0 };
    let (base, sleeve) = if left {
        ([32.0, 48.0], [48.0, 48.0])
    } else {
        ([40.0, 16.0], [40.0, 32.0])
    };
    // Centre of the cube, to inflate the sleeve layer slightly.
    let mut centre = [0.0f32; 3];
    let mut n = 0.0;
    for face in &bone.faces {
        for c in &face.corners {
            for i in 0..3 {
                centre[i] += c[i];
            }
            n += 1.0;
        }
    }
    if n > 0.0 {
        for c in &mut centre {
            *c /= n;
        }
    }
    for (origin, inflate) in [(base, 1.0f32), (sleeve, 1.12)] {
        for face in &bone.faces {
            // Standard skin box layout, with the gun hand's flipped orientation: the fist is at the
            // grip and the sleeve runs back toward the camera.
            let mapped = match face.dir {
                "up" => "down",
                "down" => "up",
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
            if inflate != 1.0 {
                for c in &mut corners {
                    for i in 0..3 {
                        c[i] = centre[i] + (c[i] - centre[i]) * inflate;
                    }
                }
            }
            let _ = draw.quad(skin, corners, uv, 0xFFFFFF);
        }
    }
}

/// Positions (view space, blocks) of marker bones found while drawing the gun.
#[derive(Clone, Copy, Debug, Default)]
pub struct FpMarks {
    pub muzzle: Option<[f32; 3]>,
    pub shell: Option<[f32; 3]>,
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
    recoil_kick: f32,
    recoil_pitch: f32,
    idle_sway: [f32; 2],
    muzzle_flash_active: bool,
    ammo_count: u32,
    arm_skin: Option<(&str, bool)>,
    flash_tex: Option<(&str, f32)>,
) -> FpMarks {
    let mut tracked = TrackedDraw { draw: raw_draw, m: Mat::IDENTITY, stack: Vec::new() };
    let draw = &mut tracked;
    let mut muzzle = FpMarks::default();
    let ads = ads_progress.clamp(0.0, 1.0);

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
    let total_rot = [
        view_rot[0] + cam_tf.rotation[0],
        view_rot[1] + cam_tf.rotation[1],
        view_rot[2] + cam_tf.rotation[2],
    ];

    draw.push();

    // Subtle hipfire sway + recoil impulse in camera space
    let sway_scale = 1.0 - ads * 0.85;
    draw.translate([
        idle_sway[0] * sway_scale,
        idle_sway[1] * sway_scale,
        recoil_kick * 0.045,
    ]);
    if recoil_pitch.abs() > 1e-4 {
        draw.rotate_about([1.0, 0.0, 0.0], recoil_pitch * 1.6, [0.0, 0.0, 0.0]);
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
    let is_reloading = anim.is_reloading();

    for &root_idx in &model.root_bones {
        draw_bone_recursive(
            draw,
            &mut muzzle,
            model,
            root_idx,
            anim,
            muzzle_flash_active,
            ammo_count,
            is_reloading,
            active_sprite,
            hand_sprite,
            flash_sprite,
            flash_real,
        );
    }

    draw.pop();
    muzzle
}

/// Draws particle billboards (view space, camera at the origin looking down -z).
pub fn draw_particles(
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
        let (hw, hh) = (b.width * 0.5, b.height * 0.5);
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
