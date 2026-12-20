//! Workbenches drawn from the gunpack's own block models, in the world and as item icons.

use std::sync::Arc;

use mod_api::{
    BlockEntityUpdateTagEvent, Compound, OnBlockPlacedByEvent, ServerHost,
    Text, TooltipEvent,
    BlockEntityDrawContext, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart, BlockEntitySubmitEvent, ClientHost,
    DynamicTextureError, Identifier, ItemBarEvent, ItemDecorationsEvent, ItemPart, PackType,
};

use super::ClientRenderState;
use super::bedrock_geo::{bake_model, parse_bedrock_geo};
use crate::ammo_box::BoxData;
use crate::gunpack::ResourceId;
use crate::runtime::TaczRuntime;
use crate::storage::STORAGES;
use crate::workbench::{BENCHES, parse};

pub(super) const ICON: usize = 32;

/// Corners, `uv`, whether the face glows, which of the model's textures, and its `0xRRGGBB` tint.
pub(super) type Quad = ([[f32; 3]; 4], [f32; 4], bool, usize, u32);
/// TaCZ's colour of an undyed ammo box (`AmmoBoxItem.getTagColor`).
const OLIVE: u32 = 0x727D6B;
pub(super) type Texture = (Vec<u8>, usize, usize);

pub struct Bench {
    pub(super) sprites: Vec<String>,
    /// Corners in blocks about the block's floor centre.
    pub(super) quads: Vec<Quad>,
}

/// The inventory picture: an orthographic look from above and to the side, painted far to near.
pub(super) fn icon(quads: &[Quad], textures: &[Texture], yaw: f32) -> Vec<u8> {
    let (yaw, pitch) = (yaw.to_radians(), 25.0_f32.to_radians());
    let turn = |p: [f32; 3]| {
        let x = p[0] * yaw.cos() + p[2] * yaw.sin();
        let z = -p[0] * yaw.sin() + p[2] * yaw.cos();
        [x, p[1] * pitch.cos() - z * pitch.sin(), p[1] * pitch.sin() + z * pitch.cos()]
    };
    let turned: Vec<[[f32; 3]; 4]> = quads.iter().map(|q| q.0.map(turn)).collect();
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in turned.iter().flatten() {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-3);
    let scale = (ICON - 2) as f32 / span;
    let place = |p: [f32; 3]| {
        [
            (p[0] - (lo[0] + hi[0]) * 0.5) * scale + ICON as f32 * 0.5,
            ICON as f32 * 0.5 - (p[1] - (lo[1] + hi[1]) * 0.5) * scale,
            p[2],
        ]
    };
    let mut out = vec![0u8; ICON * ICON * 4];
    let mut depth = vec![f32::NEG_INFINITY; ICON * ICON];
    for (quad, (_, uv, _, which, tint)) in turned.iter().zip(quads) {
        let (texture, tw, th) = (&textures[*which].0, textures[*which].1, textures[*which].2);
        let c = quad.map(place);
        // Corner order is top-left, bottom-left, bottom-right, top-right.
        let at = [[uv[0], uv[1]], [uv[0], uv[3]], [uv[2], uv[3]], [uv[2], uv[1]]];
        for [a, b, d] in [[0usize, 1, 2], [0, 2, 3]] {
            let (p, q, r) = (c[a], c[b], c[d]);
            let area = (q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1]);
            if area.abs() < 1e-6 {
                continue;
            }
            let min = |k: usize| p[k].min(q[k]).min(r[k]).floor().max(0.0) as usize;
            let max = |k: usize| (p[k].max(q[k]).max(r[k]).ceil().max(0.0) as usize).min(ICON - 1);
            for y in min(1)..=max(1) {
                for x in min(0)..=max(0) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w1 = ((px - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (py - p[1])) / area;
                    let w2 = ((q[0] - p[0]) * (py - p[1]) - (px - p[0]) * (q[1] - p[1])) / area;
                    let w0 = 1.0 - w1 - w2;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let z = w0 * p[2] + w1 * q[2] + w2 * r[2];
                    let i = y * ICON + x;
                    if z <= depth[i] {
                        continue;
                    }
                    let tex = |k: usize, size: usize| {
                        let v = (w0 * at[a][k] + w1 * at[b][k] + w2 * at[d][k]) / 16.0 * size as f32;
                        (v.max(0.0) as usize).min(size - 1)
                    };
                    let t = (tex(1, th) * tw + tex(0, tw)) * 4;
                    if texture[t + 3] < 25 {
                        continue;
                    }
                    depth[i] = z;
                    for k in 0..4 {
                        let by = if k == 3 { 255 } else { (tint >> (16 - 8 * k)) & 0xFF };
                        out[i * 4 + k] = (u32::from(texture[t + k]) * by / 255) as u8;
                    }
                }
            }
        }
    }
    out
}

pub(super) fn upload(host: &mut dyn ClientHost, sprite: &str, w: u32, h: u32, rgba: &[u8]) -> bool {
    let Ok(id) = Identifier::parse(sprite) else { return false };
    matches!(host.create_dynamic_texture(&id, w, h, rgba), Ok(()) | Err(DynamicTextureError::NameTaken))
}

fn load(host: &mut dyn ClientHost, cr: &mut ClientRenderState, name: &str) -> Option<Bench> {
    let geo = cr.assets.read_geo_json(&ResourceId::parse(&format!("tacz:block/{name}")).ok()?)?;
    let mut model = bake_model(&parse_bedrock_geo(&geo).ok()?);
    super::reticle::flatten(&mut model);
    let quads: Vec<Quad> = model
        .bones
        .iter()
        .flat_map(|b| {
            let glows = b.name.ends_with("_illuminated");
            b.faces.iter().map(move |f| (f.corners, f.uv, glows, 0, 0xFFFFFF))
        })
        .collect();
    let tex = cr.assets.get_texture(&ResourceId::parse(&format!("tacz:block/uv/{name}")).ok()?)?;
    let sprite = format!("tacz:bench/{name}");
    let textures = [(tex.rgba.clone(), tex.width as usize, tex.height as usize)];
    let picture = icon(&quads, &textures, 35.0);
    (upload(host, &sprite, tex.width, tex.height, &tex.rgba)
        && upload(host, &format!("{sprite}_icon"), ICON as u32, ICON as u32, &picture))
    .then_some(Bench { sprites: vec![sprite], quads })
}

/// The ammo box models, in `tacz:ammo_statue` order.
const BOXES: [&str; 9] = [
    "iron_ammo_box_open",
    "iron_ammo_box_close",
    "gold_ammo_box_open",
    "gold_ammo_box_close",
    "diamond_ammo_box_open",
    "diamond_ammo_box_close",
    "creative_ammo_box_open",
    "creative_ammo_box_close",
    "all_type_creative_ammo_box",
];

/// A vanilla block-model (`elements`) face, its corners ordered top left, bottom left, bottom right,
/// top right as seen from outside.
fn face_corners(dir: &str, a: [f32; 3], b: [f32; 3]) -> Option<[[f32; 3]; 4]> {
    let ([x0, y0, z0], [x1, y1, z1]) = (a, b);
    Some(match dir {
        "north" => [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]],
        "south" => [[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]],
        "west" => [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
        "east" => [[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]],
        "up" => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        "down" => [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        _ => return None,
    })
}

pub(super) fn element_quads(model: &serde_json::Value, textures: &mut Vec<String>) -> Vec<Quad> {
    let numbers = |v: &serde_json::Value| -> [f32; 3] {
        std::array::from_fn(|k| v[k].as_f64().unwrap_or(0.0) as f32)
    };
    let mut out = Vec::new();
    for element in model["elements"].as_array().into_iter().flatten() {
        let (from, to) = (numbers(&element["from"]), numbers(&element["to"]));
        let turn = &element["rotation"];
        let angle = (turn["angle"].as_f64().unwrap_or(0.0) as f32).to_radians();
        let origin = numbers(&turn["origin"]);
        let (u, v) = match turn["axis"].as_str() {
            Some("x") => (1, 2),
            Some("y") => (2, 0),
            _ => (0, 1),
        };
        for (dir, face) in element["faces"].as_object().into_iter().flatten() {
            let Some(mut corners) = face_corners(dir, from, to) else { continue };
            let Some(name) = face["texture"]
                .as_str()
                .and_then(|key| model["textures"][key.trim_start_matches('#')].as_str())
            else {
                continue;
            };
            let which = textures.iter().position(|t| t == name).unwrap_or_else(|| {
                textures.push(name.to_owned());
                textures.len() - 1
            });
            for p in &mut corners {
                let (a, b) = (p[u] - origin[u], p[v] - origin[v]);
                p[u] = origin[u] + a * angle.cos() - b * angle.sin();
                p[v] = origin[v] + a * angle.sin() + b * angle.cos();
                *p = [p[0] / 16.0 - 0.5, p[1] / 16.0, p[2] / 16.0 - 0.5];
            }
            corners.rotate_right((face["rotation"].as_u64().unwrap_or(0) / 90 % 4) as usize);
            let uv = std::array::from_fn(|k| face["uv"][k].as_f64().unwrap_or(0.0) as f32);
            let tint = if face["tintindex"].as_i64() == Some(0) { OLIVE } else { 0xFFFFFF };
            out.push((corners, uv, false, which, tint));
        }
    }
    out
}

/// A vanilla block model from the gunpack folder (or bundled mod `ClientResources` fallback),
/// with its inventory picture uploaded as `picture`.
fn load_elements(host: &mut dyn ClientHost, cr: &mut ClientRenderState, rel: &str, picture: &str, yaw: f32) -> Option<Bench> {
    let dir = host.instance_dir().join("tacz");
    let read = |model_rel: &str| {
        let pack_rel = format!("assets/tacz/models/{model_rel}.json");
        if let Some(bytes) = crate::gunpack::loader::read_pack_resource(&dir, &pack_rel)
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        {
            return Some(val);
        }
        // Bundled ammo_storage element models live under `models/bench/` so they do not override
        // the hidden-GUI `models/block/ammo_storage*.json` item models.
        let mod_rel = model_rel
            .strip_prefix("block/ammo_storage")
            .map(|suffix| format!("tacz:models/bench/ammo_storage{suffix}.json"))
            .unwrap_or_else(|| format!("tacz:models/{model_rel}.json"));
        let ident = Identifier::parse(&mod_rel).ok()?;
        let bytes = host.resource(PackType::ClientResources, &ident)?;
        let text = std::str::from_utf8(&bytes).ok()?;
        serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')).ok()
    };
    let mut model = read(rel)?;
    // The gold and diamond storages only swap the texture of their parent's shape.
    if model["elements"].is_null()
        && let Some(parent) = model["parent"].as_str().and_then(|p| p.strip_prefix("tacz:"))
    {
        model["elements"] = read(parent)?["elements"].clone();
    }
    let mut names = Vec::new();
    let quads = element_quads(&model, &mut names);
    let mut textures = Vec::new();
    let mut sprites = Vec::new();
    for name in &names {
        let res_id = ResourceId::parse(name).ok()?;
        let mut tex = if let Some(found) = cr.assets.get_texture(&res_id).cloned() {
            found
        } else {
            let mod_tex_id = format!("tacz:textures/{}.png", res_id.path().trim_start_matches('/'));
            let ident = Identifier::parse(&mod_tex_id).ok()?;
            let bytes = host.resource(PackType::ClientResources, &ident)?;
            super::display_data::DecodedTexture::decode_png(&bytes).ok()?
        };
        while tex.width > 256 || tex.height > 256 {
            tex = super::downscale_rgba_2x(&tex);
        }
        let sprite = format!("tacz:box/{}", name.trim_start_matches("tacz:"));
        if !upload(host, &sprite, tex.width, tex.height, &tex.rgba) {
            return None;
        }
        textures.push((tex.rgba.clone(), tex.width as usize, tex.height as usize));
        sprites.push(sprite);
    }
    let image = icon(&quads, &textures, yaw);
    upload(host, picture, ICON as u32, ICON as u32, &image).then_some(Bench { sprites, quads })
}

/// Loads the three models and uploads their textures, once.
pub fn prepare(host: &mut dyn ClientHost, cr: &mut ClientRenderState) {
    if cr.benches.is_some() {
        return;
    }
    let benches = BENCHES
        .iter()
        .map(|(id, _)| load(host, cr, id.trim_start_matches("tacz:")).map(Arc::new))
        .collect();
    cr.benches = Some(benches);
    cr.ammo_boxes = (0..BOXES.len())
        .map(|at| load_elements(host, cr, &format!("item/ammo_box/{}", BOXES[at]), &format!("tacz:box/icon{at}"), 25.0).map(Arc::new))
        .collect();
    cr.storages = STORAGES
        .iter()
        .enumerate()
        .map(|(tier, (id, _))| {
            let rel = format!("block/{}", id.trim_start_matches("tacz:"));
            load_elements(host, cr, &rel, &format!("tacz:box/storage{tier}"), 215.0).map(Arc::new)
        })
        .collect();
}

pub(super) fn quads(draw: &mut dyn BlockEntityDrawContext, model: &Bench) {
    let light = draw.light();
    for (corners, uv, glows, which, tint) in &model.quads {
        if *glows {
            draw.set_light(0x00F0_00F0);
        }
        let _ = draw.quad(&model.sprites[*which], *corners, *uv, *tint);
        if *glows {
            draw.set_light(light);
        }
    }
}

/// Draws `model` in a first-person hand: vanilla's arm placement, then `pose`.
pub(super) fn held(
    model: &Bench,
    left: bool,
    equip: f32,
    swing: f32,
    draw: &mut dyn BlockEntityDrawContext,
    pose: impl FnOnce(&mut dyn BlockEntityDrawContext),
) {
    let side = if left { -1.0 } else { 1.0 };
    let swung = swing.sqrt() * std::f32::consts::PI;
    draw.push();
    draw.translate([
        side * -0.4 * swung.sin(),
        0.2 * (swung * 2.0).sin(),
        -0.2 * (swing * std::f32::consts::PI).sin(),
    ]);
    draw.translate([side * 0.56, -0.52 - 0.6 * equip, -0.72]);
    pose(draw);
    quads(draw, model);
    draw.pop();
}

/// A workbench held in the first person, by the gunpack's `display/blocks` numbers for each hand.
pub fn render_held(runtime: &TaczRuntime, at: usize, left: bool, equip: f32, swing: f32, draw: &mut dyn BlockEntityDrawContext) -> bool {
    let Some(model) = bench(runtime, at) else { return false };
    let (yaw, scale, shift) = match (at, left) {
        (0, false) => (90.0, 0.25, 0.0),
        (0, true) => (90.0, 0.25, 0.25),
        (_, false) => (45.0, 0.4, 0.0),
        (_, true) => (225.0, 0.4, 0.0),
    };
    held(&model, left, equip, swing, draw, |draw| {
        draw.translate([0.0, 0.0, shift]);
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0, 0.0, 0.0]);
        draw.scale([scale; 3]);
        draw.translate([0.0, -0.5, 0.0]);
    });
    true
}

/// An ammo box held in the first person, by its model's `display` numbers.
pub fn render_held_box(runtime: &TaczRuntime, picture: usize, left: bool, equip: f32, swing: f32, draw: &mut dyn BlockEntityDrawContext) -> bool {
    let model = runtime.client_render.lock().ok().and_then(|cr| cr.ammo_boxes.get(picture)?.clone());
    let Some(model) = model else { return false };
    held(&model, left, equip, swing, draw, |draw| {
        draw.translate([0.0, 7.5 / 16.0, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], -30.0, [0.0, 0.0, 0.0]);
        draw.translate([0.0, -0.5, 0.0]);
    });
    true
}

fn bench(runtime: &TaczRuntime, at: usize) -> Option<Arc<Bench>> {
    runtime.client_render.lock().ok()?.benches.as_ref()?.get(at)?.clone()
}

#[derive(Clone)]
pub struct BenchRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for BenchRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for BenchRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some((at, facing, main)) = host.block_state_string(event.state).and_then(|s| parse(&s)) else {
            return;
        };
        if !main {
            return;
        }
        let Some(model) = bench(&self.runtime, at) else { return };
        // TaCZ `parseRotation`, turned from its renderer's mirrored space into the world's.
        let base = if at == 0 { 90.0 } else { 180.0 };
        let turn = base - 90.0 * facing as f32;
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], turn, [0.0, 0.0, 0.0]);
        quads(draw, &model);
        draw.pop();
    }

    fn block_entity_render_bounding_box(&self, _host: &dyn ClientHost, event: &mut BlockEntityRenderBoundingBoxEvent<'_>) {
        // The models reach into the blocks around.
        for k in 0..3 {
            event.bounds[k] -= 1.0;
            event.bounds[k + 3] += 1.0;
        }
    }
}

#[derive(Clone)]
pub struct BenchIcon {
    pub at: usize,
}

#[mod_api::horizon_part]
impl ItemPart for BenchIcon {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let sprite = format!("tacz:bench/{}_icon", BENCHES[self.at].0.trim_start_matches("tacz:"));
        event.draw.sprite(&sprite, [0.0, 0.0, ICON as f32, ICON as f32], [event.x, event.y, 16.0, 16.0], None);
        let count = event.stack.count();
        if count > 1 {
            let label = count.to_string();
            let width = event.draw.text_width(&label);
            event.draw.text(&label, [event.x + 17.0 - width, event.y + 9.0], 0xFFFF_FFFF, true);
        }
    }
}

#[derive(Clone)]
pub struct AmmoBoxPart {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl ItemPart for AmmoBoxPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let sprite = format!("tacz:box/icon{}", BoxData::read(event.stack).picture());
        event.draw.sprite(&sprite, [0.0, 0.0, ICON as f32, ICON as f32], [event.x, event.y, 16.0, 16.0], None);
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut ItemBarEvent<'_>) {
        let data = BoxData::read(event.stack);
        let size = data.ammo.as_ref().and_then(|id| self.runtime.store.load_full().ammo_index.get(id).map(|i| i.stack_size.clamp(1, 64)));
        if let Some(size) = size
            && !data.creative
            && !data.all_types
            && data.count > 0
        {
            *event.bar = Some(((1 + 12 * data.count / data.capacity(size)).min(13) as i32, 0x00FF00));
        }
    }

    fn tooltip(&self, _host: &dyn ClientHost, event: &mut TooltipEvent<'_>) {
        let data = BoxData::read(event.stack);
        let mut line = |text: Text, color: u32| event.lines.push((text, color));
        let key = |name: &str| Text::translate(format!("tooltip.tacz.ammo_box.{name}"), Vec::new());
        if let Some(id) = data.ammo.as_ref().filter(|_| data.count > 0) {
            let name = crate::gunpack::lang::ammo_name(id.namespace(), id.path());
            let count = if data.creative { "∞".to_owned() } else { data.count.to_string() };
            line(Text::literal(format!("{name} × {count}")), 0xFFFF_FFFF);
        }
        if data.all_types {
            line(key("usage.all_type_creative"), 0xFFAA_00FF);
        } else if data.creative {
            line(key("usage.creative.1"), 0xFFFF_55FF);
            line(key("usage.creative.2"), 0xFFFF_55FF);
        } else {
            line(key("usage.deposit"), 0xAAAA_AAFF);
            line(key("usage.remove"), 0xAAAA_AAFF);
        }
    }
}

/// Blockstate turns of the storage, by `FACINGS`.
const STORAGE_TURNS: [f32; 4] = [180.0, 90.0, 0.0, -90.0];

fn storage_model(runtime: &TaczRuntime, tier: usize) -> Option<Arc<Bench>> {
    runtime.client_render.lock().ok()?.storages.get(tier)?.clone()
}

pub fn render_held_storage(runtime: &TaczRuntime, tier: usize, left: bool, equip: f32, swing: f32, draw: &mut dyn BlockEntityDrawContext) -> bool {
    let Some(model) = storage_model(runtime, tier) else { return false };
    held(&model, left, equip, swing, draw, |draw| {
        draw.rotate_about([0.0, 1.0, 0.0], if left { 225.0 } else { 45.0 }, [0.0, 0.0, 0.0]);
        draw.scale([0.4; 3]);
        draw.translate([0.0, -0.5, 0.0]);
    });
    true
}

#[derive(Clone)]
pub struct StorageRender {
    pub runtime: Arc<TaczRuntime>,
}

#[mod_api::horizon_part]
impl BlockPart for StorageRender {}

#[mod_api::horizon_part]
impl BlockEntityPart for StorageRender {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some((tier, facing)) = host.block_state_string(event.state).and_then(|s| crate::storage::parse(&s)) else {
            return;
        };
        let Some(model) = storage_model(&self.runtime, tier) else { return };
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5, 0.0, 0.5]);
        draw.rotate_about([0.0, 1.0, 0.0], STORAGE_TURNS[facing], [0.0, 0.0, 0.0]);
        quads(draw, &model);
        draw.pop();
    }

    /// Sends clients the contents, which the storage screen reads.
    fn block_entity_update_tag(&self, event: &mut BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        Some(event.entity.nbt.clone())
    }
}

#[derive(Clone)]
pub struct StorageItem {
    pub tier: usize,
}

#[mod_api::horizon_part]
impl ItemPart for StorageItem {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let sprite = format!("tacz:box/storage{}", self.tier);
        event.draw.sprite(&sprite, [0.0, 0.0, ICON as f32, ICON as f32], [event.x, event.y, 16.0, 16.0], None);
        let count = event.stack.count();
        if count > 1 {
            let label = count.to_string();
            let width = event.draw.text_width(&label);
            event.draw.text(&label, [event.x + 17.0 - width, event.y + 9.0], 0xFFFF_FFFF, true);
        }
    }

    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        crate::storage::restore(host, event.placer, event.pos, event.stack);
    }
}
