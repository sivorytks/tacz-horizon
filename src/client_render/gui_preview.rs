//! The turning model on the left of a workbench screen.

use std::sync::Mutex;

use mod_api::{ClientHost, DynamicTextureError, Identifier, SCENE_MAX_TEXTURED_QUADS};

use super::ClientRenderState;
use super::bedrock_geo::{BakedGeoModel, bake_model, parse_bedrock_geo};
use super::first_person::should_skip_bone;
use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;

const SPRITE: &str = "tacz:ui/preview";
const SIDE: u32 = 256;

#[derive(Clone)]
pub struct Preview {
    key: String,
    pub sprite: String,
    /// Corners around the model's middle, and each corner's place on the sprite.
    pub quads: Vec<([[f32; 3]; 4], [[f32; 2]; 4])>,
    /// The model's longest side, in blocks.
    pub extent: f32,
}

static CURRENT: Mutex<Option<Preview>> = Mutex::new(None);
static UPLOADED: Mutex<bool> = Mutex::new(false);

pub fn current() -> Option<Preview> {
    CURRENT.lock().ok()?.clone()
}

/// Model and texture of a gun, attachment or round; the far-off (`lod`) model when there is one.
fn parts(store: &GunPackStore, cr: &ClientRenderState, kind: &str, id: &ResourceId) -> Option<(ResourceId, ResourceId)> {
    match kind {
        "gun" => {
            let d = cr.assets.resolve_gun_display(store, id)?;
            match &d.lod {
                Some(lod) => Some((lod.model.clone(), lod.texture.clone())),
                None => Some((d.model.clone()?, d.texture.clone()?)),
            }
        }
        "ammo" => {
            let d = cr.assets.ammo_displays.get(&store.ammo_index.get(id)?.display)?;
            Some((d.model.clone()?, d.texture.clone()?))
        }
        _ => {
            let d = cr.assets.attachment_displays.get(&store.attachments_index.get(id)?.display)?;
            Some((d.model.clone()?, d.texture.clone()?))
        }
    }
}

type Quads = Vec<([[f32; 3]; 4], [[f32; 2]; 4])>;

fn gather(model: &BakedGeoModel) -> (Quads, f32) {
    let mut posed = model.clone();
    super::reticle::flatten(&mut posed);
    let mut quads = Quads::new();
    let mut stack = posed.root_bones.clone();
    while let Some(i) = stack.pop() {
        let bone = &posed.bones[i];
        let name = bone.name.as_str();
        // Locators, loose rounds, hands, reticles and the flash are not part of the thing itself.
        if should_skip_bone(name, false, 1, false)
            || name.ends_with("hand_pos")
            || super::reticle::is_division(name)
        {
            continue;
        }
        stack.extend_from_slice(&bone.children);
        for f in &bone.faces {
            let [u0, v0, u1, v1] = f.uv.map(|v| v / 16.0);
            quads.push((f.corners, [[u0, v0], [u0, v1], [u1, v1], [u1, v0]]));
        }
    }
    quads.truncate(SCENE_MAX_TEXTURED_QUADS);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in quads.iter().flat_map(|q| q.0) {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    for q in &mut quads {
        for p in &mut q.0 {
            for k in 0..3 {
                p[k] -= (min[k] + max[k]) * 0.5;
            }
        }
    }
    let extent = (0..3).map(|k| max[k] - min[k]).fold(0.1, f32::max);
    (quads, extent)
}

/// Bakes and uploads the preview of `id` unless it is already the current one.
pub fn prepare(host: &mut dyn ClientHost, store: &GunPackStore, cr: &mut ClientRenderState, kind: &str, id: &ResourceId) {
    let key = format!("{kind}:{id}");
    if current().is_some_and(|p| p.key == key) {
        return;
    }
    let built = (|| {
        let (model_id, texture_id) = parts(store, cr, kind, id)?;
        let geo = parse_bedrock_geo(&cr.assets.read_geo_json(&model_id)?).ok()?;
        let (quads, extent) = gather(&bake_model(&geo));
        let tex = cr.assets.get_texture(&texture_id)?.clone();
        let canvas = super::resample_nearest(&tex, SIDE, SIDE);
        let ident = Identifier::parse(SPRITE).ok()?;
        let mut uploaded = UPLOADED.lock().ok()?;
        let result = if *uploaded {
            host.update_dynamic_texture(&ident, SIDE, SIDE, &canvas.rgba)
        } else {
            host.create_dynamic_texture(&ident, SIDE, SIDE, &canvas.rgba)
        };
        if !matches!(result, Ok(()) | Err(DynamicTextureError::NameTaken)) {
            log::warn!("[tacz] preview texture upload failed: {result:?}");
            return None;
        }
        *uploaded = true;
        Some(Preview { key: key.clone(), sprite: SPRITE.into(), quads, extent })
    })();
    if let Ok(mut c) = CURRENT.lock() {
        // Nothing to show still counts as current, so it is not retried every tick.
        *c = Some(built.unwrap_or(Preview { key, sprite: SPRITE.into(), quads: Vec::new(), extent: 1.0 }));
    }
}
