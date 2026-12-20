//! World and inventory renderers for TaCZ prop blocks and entities:
//! `target`, `statue`, `gun_pegboard`, `glow_gun_pegboard`, `gun_display_case`, and `target_minecart`.

use std::sync::Arc;

use mod_api::{
    BlockEntityDrawContext, BlockEntityPart, BlockEntityRenderBoundingBoxEvent,
    BlockEntitySubmitEvent, BlockPart, ClientHost, Identifier, ItemDecorationsEvent, ItemPart,
    PackType, WorldDepth, WorldDrawContext, WorldQuad,
};

use super::ClientRenderState;
use super::bedrock_geo::{bake_model, parse_bedrock_geo};
use super::bench::{Bench, ICON, Quad, element_quads, icon, quads, upload};
use super::display_data::DecodedTexture;
use crate::props::{
    BLOCK_GLOW_GUN_PEGBOARD, BLOCK_GUN_DISPLAY_CASE, BLOCK_GUN_PEGBOARD, BLOCK_STATUE,
    BLOCK_TARGET, parse_display_case, parse_facing, parse_is_main, parse_pegboard,
    read_pegboard_color,
};
use crate::runtime::TaczRuntime;

/// Facing turns (deg) matching `FACINGS = ["south", "west", "north", "east"]`.
const PROP_TURNS: [f32; 4] = [180.0, 90.0, 0.0, -90.0];

/// Pre-baked prop models and color-sampled `target_minecart` world geometry.
#[derive(Clone)]
pub struct PropsCache {
    pub target: Option<Arc<Bench>>,
    pub statue: Option<Arc<Bench>>,
    pub pegboard: Option<Arc<Bench>>,
    pub glow_pegboard: Option<Arc<Bench>>,
    pub display_case_frame: Option<Arc<Bench>>,
    pub display_case_door: Option<Arc<Bench>>,
    pub target_minecart_tris: Vec<([[f32; 3]; 4], u32, bool)>,
}

fn read_resource(host: &dyn ClientHost, id: &str) -> Option<Vec<u8>> {
    let ident = Identifier::parse(id).ok()?;
    host.resource(PackType::ClientResources, &ident)
}

fn read_json_res(host: &dyn ClientHost, id: &str) -> Option<serde_json::Value> {
    let bytes = read_resource(host, id)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn read_png_res(host: &dyn ClientHost, id: &str) -> Option<DecodedTexture> {
    let bytes = read_resource(host, id)?;
    DecodedTexture::decode_png(&bytes).ok()
}

fn load_bedrock_prop(
    host: &mut dyn ClientHost,
    geo_res: &str,
    tex_res: &str,
    sprite_id: &str,
    icon_id: Option<&str>,
    yaw: f32,
    skip_bones: &[&str],
) -> Option<(Arc<Bench>, DecodedTexture)> {
    let bytes = read_resource(host, geo_res)?;
    let geo_text = std::str::from_utf8(&bytes).ok()?;
    let mut model = bake_model(&parse_bedrock_geo(geo_text).ok()?);
    super::reticle::flatten(&mut model);
    let q: Vec<Quad> = model
        .bones
        .iter()
        .filter(|b| !skip_bones.contains(&b.name.as_str()))
        .flat_map(|b| {
            let glows = b.name.ends_with("_illuminated");
            b.faces
                .iter()
                .map(move |f| (f.corners, f.uv, glows, 0usize, 0xFFFFFF))
        })
        .collect();
    let tex = read_png_res(host, tex_res)?;
    if !upload(host, sprite_id, tex.width, tex.height, &tex.rgba) {
        return None;
    }
    if let Some(icon_sprite) = icon_id {
        let textures = [(tex.rgba.clone(), tex.width as usize, tex.height as usize)];
        let img = icon(&q, &textures, yaw);
        if !upload(host, icon_sprite, ICON as u32, ICON as u32, &img) {
            return None;
        }
    }
    Some((
        Arc::new(Bench {
            sprites: vec![sprite_id.to_owned()],
            quads: q,
        }),
        tex,
    ))
}

fn load_element_prop(
    host: &mut dyn ClientHost,
    model_res: &[&str],
    tex_res: &str,
    sprite_id: &str,
    icon_id: Option<&str>,
    glow_top: bool,
    yaw: f32,
) -> Option<Arc<Bench>> {
    let mut all_quads = Vec::new();
    let mut names = Vec::new();
    for res in model_res {
        let Some(model) = read_json_res(host, res) else {
            continue;
        };
        let mut q = element_quads(&model, &mut names);
        if glow_top {
            for item in &mut q {
                if item.0.iter().all(|c| c[1] > 0.9) {
                    item.2 = true;
                }
            }
        }
        all_quads.extend(q);
    }
    if all_quads.is_empty() {
        return None;
    }
    let tex = read_png_res(host, tex_res)?;
    if !upload(host, sprite_id, tex.width, tex.height, &tex.rgba) {
        return None;
    }
    if let Some(icon_sprite) = icon_id {
        let textures = [(tex.rgba.clone(), tex.width as usize, tex.height as usize)];
        let img = icon(&all_quads, &textures, yaw);
        if !upload(host, icon_sprite, ICON as u32, ICON as u32, &img) {
            return None;
        }
    }
    let sprites = vec![sprite_id.to_owned(); names.len().max(1)];
    Some(Arc::new(Bench {
        sprites,
        quads: all_quads,
    }))
}

fn sample_avg_rgb(tex: &DecodedTexture, uv: [f32; 4]) -> Option<u32> {
    let (tw, th) = (tex.width as f32, tex.height as f32);
    let x0 = ((uv[0].min(uv[2]) / 16.0 * tw).floor().max(0.0) as u32).min(tex.width.saturating_sub(1));
    let x1 = ((uv[0].max(uv[2]) / 16.0 * tw).ceil().max(0.0) as u32).clamp(x0 + 1, tex.width);
    let y0 = ((uv[1].min(uv[3]) / 16.0 * th).floor().max(0.0) as u32).min(tex.height.saturating_sub(1));
    let y1 = ((uv[1].max(uv[3]) / 16.0 * th).ceil().max(0.0) as u32).clamp(y0 + 1, tex.height);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * tex.width + x) * 4) as usize;
            let a = *tex.rgba.get(idx + 3)?;
            if a < 64 {
                continue;
            }
            r += u64::from(*tex.rgba.get(idx)?);
            g += u64::from(*tex.rgba.get(idx + 1)?);
            b += u64::from(*tex.rgba.get(idx + 2)?);
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    Some(0xFF00_0000 | (((r / n) as u32) << 16) | (((g / n) as u32) << 8) | ((b / n) as u32))
}

fn build_target_minecart_quads(
    bench: &Bench,
    tex: &DecodedTexture,
) -> Vec<([[f32; 3]; 4], u32, bool)> {
    let mut out = Vec::with_capacity(bench.quads.len());
    for (corners, uv, glows, _, _) in &bench.quads {
        let Some(rgb) = sample_avg_rgb(tex, *uv) else {
            continue;
        };
        let mut raised = *corners;
        for c in &mut raised {
            // Lift wheel bottoms (`Y = -3.42` texels) onto ground/rail level.
            c[1] += 3.42 / 16.0;
        }
        out.push((raised, rgb, *glows));
    }
    out
}

/// Uploads and caches all prop block/entity models and icons once per resource load.
pub fn prepare(host: &mut dyn ClientHost, cr: &mut ClientRenderState) {
    if cr.props.is_some() {
        return;
    }
    let target = load_bedrock_prop(
        host,
        "tacz:models/bedrock/target.json",
        "tacz:textures/block/target.png",
        "tacz:prop/target",
        Some("tacz:prop/target_icon"),
        15.0,
        &["head"],
    )
    .map(|(b, _)| b);

    let statue = load_bedrock_prop(
        host,
        "tacz:models/bedrock/statue.json",
        "tacz:textures/block/statue.png",
        "tacz:prop/statue",
        None,
        25.0,
        &[],
    )
    .map(|(b, _)| b);
    if let Some(img) = read_png_res(host, "tacz:textures/item/statue.png") {
        let _ = upload(host, "tacz:prop/statue_icon", img.width, img.height, &img.rgba);
    }

    let pegboard = load_element_prop(
        host,
        &["tacz:models/block/gun_pegboard.json"],
        "tacz:textures/block/pegboard.png",
        "tacz:prop/pegboard",
        Some("tacz:prop/gun_pegboard_icon"),
        false,
        215.0,
    );
    let glow_pegboard = load_element_prop(
        host,
        &["tacz:models/block/glow_gun_pegboard.json"],
        "tacz:textures/block/glow_pegboard.png",
        "tacz:prop/glow_pegboard",
        Some("tacz:prop/glow_gun_pegboard_icon"),
        true,
        215.0,
    );
    let display_case_frame = load_element_prop(
        host,
        &[
            "tacz:models/block/display_case_back_panel.json",
            "tacz:models/block/display_case_edge_down.json",
            "tacz:models/block/display_case_edge_up.json",
            "tacz:models/block/display_case_edge_left.json",
            "tacz:models/block/display_case_edge_right.json",
            "tacz:models/block/display_case_corner_left_down.json",
            "tacz:models/block/display_case_corner_left_up.json",
            "tacz:models/block/display_case_corner_right_down.json",
            "tacz:models/block/display_case_corner_right_up.json",
        ],
        "tacz:textures/block/display_case_all.png",
        "tacz:prop/display_case",
        Some("tacz:prop/gun_display_case_icon"),
        false,
        215.0,
    );
    let display_case_door = load_element_prop(
        host,
        &["tacz:models/block/display_case_glass_single.json"],
        "tacz:textures/block/display_case_all.png",
        "tacz:prop/display_case",
        None,
        false,
        215.0,
    );
    let target_minecart_tris = read_resource(host, "tacz:models/bedrock/target_minecart.json")
        .and_then(|bytes| std::str::from_utf8(&bytes).ok().map(str::to_owned))
        .and_then(|geo_text| parse_bedrock_geo(&geo_text).ok())
        .zip(read_png_res(host, "tacz:textures/entity/target_minecart.png"))
        .map(|(geo, tex)| {
            let mut model = bake_model(&geo);
            super::reticle::flatten(&mut model);
            let q: Vec<Quad> = model
                .bones
                .iter()
                .filter(|b| !matches!(b.name.as_str(), "head" | "head2"))
                .flat_map(|b| {
                    let glows = b.name.ends_with("_illuminated");
                    b.faces.iter().map(move |f| (f.corners, f.uv, glows, 0usize, 0xFFFFFF))
                })
                .collect();
            let b = Bench { sprites: Vec::new(), quads: q };
            build_target_minecart_quads(&b, &tex)
        })
        .unwrap_or_default();
    if let Some(img) = read_png_res(host, "tacz:textures/item/target_minecart.png") {
        let _ = upload(host, "tacz:prop/target_minecart_icon", img.width, img.height, &img.rgba);
    }

    // Upload grayscale pegboard textures for dyed variants.
    if let Some(img) = read_png_res(host, "tacz:textures/block/pegboard_grayscale.png") {
        let _ = upload(host, "tacz:prop/pegboard_gray", img.width, img.height, &img.rgba);
    }
    if let Some(img) = read_png_res(host, "tacz:textures/block/glow_pegboard_grayscale.png") {
        let _ = upload(host, "tacz:prop/glow_pegboard_gray", img.width, img.height, &img.rgba);
    }

    cr.props = Some(PropsCache {
        target,
        statue,
        pegboard,
        glow_pegboard,
        display_case_frame,
        display_case_door,
        target_minecart_tris,
    });
}

fn draw_tinted_quads(draw: &mut dyn BlockEntityDrawContext, model: &Bench, sprite: &str, tint: u32) {
    let saved = draw.light();
    for (corners, uv, glows, _, _) in &model.quads {
        if *glows {
            draw.set_light(0x00F0_00F0);
        }
        let _ = draw.quad(sprite, *corners, *uv, tint);
        if *glows {
            draw.set_light(saved);
        }
    }
}

/// Renders `tacz:target` using TaCZ's bedrock model + red bullseye texture.
#[derive(Clone)]
pub struct TargetRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for TargetRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for TargetRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(state) = host.block_state_string(event.state) else { return };
        if !state.starts_with(BLOCK_TARGET) {
            return;
        }
        let facing = parse_facing(&state);
        let model = self
            .runtime
            .client_render
            .lock()
            .ok()
            .and_then(|cr| cr.props.as_ref()?.target.clone());
        let Some(model) = model else { return };
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], PROP_TURNS[facing], [0.0, 0.0, 0.0]);
        quads(draw, &model);
        draw.pop();
    }

    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        event.bounds[4] += 1.5;
    }
}

/// Renders the two-block-tall `tacz:statue`.
#[derive(Clone)]
pub struct StatueRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for StatueRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for StatueRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(state) = host.block_state_string(event.state) else { return };
        if !state.starts_with(BLOCK_STATUE) || !parse_is_main(&state) {
            return;
        }
        let facing = parse_facing(&state);
        let model = self
            .runtime
            .client_render
            .lock()
            .ok()
            .and_then(|cr| cr.props.as_ref()?.statue.clone());
        let Some(model) = model else { return };
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], PROP_TURNS[facing], [0.0, 0.0, 0.0]);
        quads(draw, &model);
        draw.pop();
    }

    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        event.bounds[0] -= 1.0;
        event.bounds[3] += 1.0;
        event.bounds[4] += 2.0;
    }
}

/// Renders `tacz:gun_pegboard` and `tacz:glow_gun_pegboard` (including optional dye tint).
#[derive(Clone)]
pub struct PegboardRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for PegboardRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for PegboardRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some((glow, facing, dyed)) =
            host.block_state_string(event.state).and_then(|s| parse_pegboard(&s))
        else {
            return;
        };
        let model = self.runtime.client_render.lock().ok().and_then(|cr| {
            let p = cr.props.as_ref()?;
            if glow { p.glow_pegboard.clone() } else { p.pegboard.clone() }
        });
        let Some(model) = model else { return };
        let color = if dyed {
            read_pegboard_color(&event.entity.nbt).unwrap_or(0xFFFFFF)
        } else {
            0xFFFFFF
        };
        let sprite = match (glow, dyed) {
            (false, false) => "tacz:prop/pegboard",
            (false, true) => "tacz:prop/pegboard_gray",
            (true, false) => "tacz:prop/glow_pegboard",
            (true, true) => "tacz:prop/glow_pegboard_gray",
        };
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], PROP_TURNS[facing], [0.0, 0.0, 0.0]);
        draw_tinted_quads(draw, &model, sprite, color);
        if let Some(gun_id) = crate::props::read_displayed_gun_id(&event.entity.nbt) {
            draw_mounted_gun(&self.runtime, &gun_id, draw, [0.0, 0.52, -0.34], 0.36);
        }
        draw.pop();
    }
}

/// Renders `tacz:gun_display_case` frame and glass door (swings open when `open=true`).
#[derive(Clone)]
pub struct DisplayCaseRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for DisplayCaseRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for DisplayCaseRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some((facing, _locked, open)) =
            host.block_state_string(event.state).and_then(|s| parse_display_case(&s))
        else {
            return;
        };
        let (frame, door) = self
            .runtime
            .client_render
            .lock()
            .ok()
            .and_then(|cr| {
                let p = cr.props.as_ref()?;
                Some((p.display_case_frame.clone(), p.display_case_door.clone()))
            })
            .unwrap_or((None, None));
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], PROP_TURNS[facing], [0.0, 0.0, 0.0]);
        if let Some(frame) = frame {
            quads(draw, &frame);
        }
        if let Some(gun_id) = crate::props::read_displayed_gun_id(&event.entity.nbt) {
            draw_mounted_gun(&self.runtime, &gun_id, draw, [0.0, 0.52, 0.02], 0.34);
        }
        if let Some(door) = door {
            if open {
                draw.push();
                draw.rotate_about([0.0, 1.0, 0.0], 80.0, [-0.45, 0.0, -0.18]);
                quads(draw, &door);
                draw.pop();
            } else {
                quads(draw, &door);
            }
        }
        draw.pop();
    }
}

/// Renders crisp 2D/isometric inventory icons for all prop blocks and `target_minecart`.
#[derive(Clone)]
pub struct PropIcon {
    pub sprite: &'static str,
    pub size: f32,
}

#[mod_api::horizon_part]
impl ItemPart for PropIcon {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        event.draw.sprite(
            self.sprite,
            [0.0, 0.0, self.size, self.size],
            [event.x, event.y, 16.0, 16.0],
            None,
        );
        let count = event.stack.count();
        if count > 1 {
            let label = count.to_string();
            let width = event.draw.text_width(&label);
            event.draw.text(&label, [event.x + 17.0 - width, event.y + 9.0], 0xFFFF_FFFF, true);
        }
    }
}

fn draw_mounted_gun(
    runtime: &TaczRuntime,
    gun_id_str: &str,
    draw: &mut dyn BlockEntityDrawContext,
    offset: [f32; 3],
    half: f32,
) {
    let Ok(gun_id) = crate::gunpack::ResourceId::parse(gun_id_str) else {
        return;
    };
    let store = runtime.store.load_full();
    let Some((sprite, w, h)) = runtime.client_render.lock().ok().and_then(|cr| {
        let slot = cr.assets.resolve_gun_display(&store, &gun_id)?.slot.as_ref()?;
        super::slot_icon::resolve_slot_sprite(&cr, slot)
    }) else {
        return;
    };
    let _ = (w, h);
    let [ox, oy, oz] = offset;
    let hw = half;
    let hh = half * 0.55;
    let tint = 0xFFFF_FFFF;
    let front = [
        [ox - hw, oy - hh, oz],
        [ox + hw, oy - hh, oz],
        [ox + hw, oy + hh, oz],
        [ox - hw, oy + hh, oz],
    ];
    let back = [front[1], front[0], front[3], front[2]];
    let _ = draw.quad(&sprite, front, [0.0, 1.0, 1.0, 0.0], tint);
    let _ = draw.quad(&sprite, back, [1.0, 1.0, 0.0, 0.0], tint);
}

/// Renders a held TaCZ prop block (`statue`, `gun_pegboard`, `glow_gun_pegboard`,
/// `gun_display_case`, `target`) using its real 3D [`PropsCache`] model.
pub fn render_held_prop(
    runtime: &TaczRuntime,
    item_id: &str,
    left: bool,
    equip: f32,
    swing: f32,
    draw: &mut dyn BlockEntityDrawContext,
) -> bool {
    let (model, scale, y_off) = {
        let Ok(cr) = runtime.client_render.lock() else {
            return false;
        };
        let Some(p) = cr.props.as_ref() else {
            return false;
        };
        match item_id {
            "tacz:target" => (p.target.clone(), 0.35, -0.35),
            "tacz:statue" => (p.statue.clone(), 0.28, -0.5),
            "tacz:gun_pegboard" => (p.pegboard.clone(), 0.45, -0.35),
            "tacz:glow_gun_pegboard" => (p.glow_pegboard.clone(), 0.45, -0.35),
            "tacz:gun_display_case" => (p.display_case_frame.clone(), 0.42, -0.35),
            _ => return false,
        }
    };
    let Some(model) = model else {
        return false;
    };
    super::bench::held(&model, left, equip, swing, draw, |draw| {
        draw.rotate_about([0.0, 1.0, 0.0], if left { 225.0 } else { 45.0 }, [0.0, 0.0, 0.0]);
        draw.scale([scale; 3]);
        draw.translate([0.0, y_off, 0.0]);
    });
    true
}

/// Renders nearby `tacz:target_minecart` entities (both engine-backed and mod-tracked fallback)
/// using per-face colors sampled from `textures/entity/target_minecart.png`.
pub fn draw_target_minecarts(
    host: &dyn ClientHost,
    props: &PropsCache,
    cart_key: Option<mod_api::EntityTypeKey>,
    tracked: &[crate::props::TrackedCart],
    out: &mut Vec<WorldQuad>,
    draw: &mut dyn WorldDrawContext,
) {
    if props.target_minecart_tris.is_empty() {
        return;
    }
    let Some(player) = host.local_player() else { return };
    let Some(level) = player.entity().level(host) else { return };
    let Some(ppos) = player.entity().position(host) else { return };
    let r = 64.0;
    let min = [ppos[0] - r, ppos[1] - r, ppos[2] - r];
    let max = [ppos[0] + r, ppos[1] + r, ppos[2] + r];
    out.clear();
    let push_cart = |out: &mut Vec<WorldQuad>, pos: [f64; 3], yaw_deg: f32| {
        let yaw = (yaw_deg as f64).to_radians();
        let (sn, cs) = (yaw.sin(), yaw.cos());
        for (corners, col, _glow) in &props.target_minecart_tris {
            let wc = corners.map(|c| {
                let (x, y, z) = (f64::from(c[0]), f64::from(c[1]), f64::from(c[2]));
                [pos[0] + x * cs - z * sn, pos[1] + y, pos[2] + x * sn + z * cs]
            });
            out.push(WorldQuad::new(wc, *col, WorldDepth::Tested));
            out.push(WorldQuad::new([wc[3], wc[2], wc[1], wc[0]], *col, WorldDepth::Tested));
        }
    };
    if let Some(cart_key) = cart_key {
        for ent in level.entities_in(host, min, max).unwrap_or_default() {
            if ent.kind(host) != Some(cart_key) {
                continue;
            }
            let Some(pos) = ent.position(host) else { continue };
            let yaw_deg = ent.rotation(host).map(|rt| rt[0]).unwrap_or(0.0);
            push_cart(out, pos, yaw_deg);
        }
    }
    for cart in tracked {
        if cart.level == level
            && (cart.pos[0] - ppos[0]).abs() <= r
            && (cart.pos[1] - ppos[1]).abs() <= r
            && (cart.pos[2] - ppos[2]).abs() <= r
        {
            push_cart(out, cart.pos, cart.yaw);
        }
    }
    if !out.is_empty() {
        let _ = draw.quads(out);
    }
}

/// Checks if a block id matches one of the prop blocks (`gun_pegboard`, `glow_gun_pegboard`,
/// `gun_display_case`, `statue`, `target`).
pub fn is_interactive_prop(block_id: &str) -> bool {
    matches!(
        block_id,
        BLOCK_GUN_PEGBOARD | BLOCK_GLOW_GUN_PEGBOARD | BLOCK_GUN_DISPLAY_CASE | BLOCK_STATUE | BLOCK_TARGET
    )
}
