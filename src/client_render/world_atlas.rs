//! Textures the 3D draws sample: `BlockEntityDrawContext::quad` and `model_part` only find sprites
//! stitched into the GUI atlas (Horizon `c666da0` gave dynamic textures their own GPU images, which
//! those calls don't see and the first-person hand refuses). So every skin drawn in the world or in
//! the hand is a sprite of the `tacz:world` atlas: the mod's own block textures are listed in
//! `assets/tacz/atlases/world.json`, gunpack textures come from the [`WORLD_SPRITE_SOURCE_ID`]
//! source on every resource load.

use std::collections::BTreeMap;
use std::path::Path;

use mod_api::{ClientHost, Identifier, SpriteSourceOutput};

use crate::client_render::display_data::{ClientAssetStore, DecodedTexture};
use crate::client_render::particles::ParticleDef;
use crate::client_render::{FX_ALPHA_LEVELS, downscale_rgba_2x, resample_nearest};
use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;

pub const WORLD_ATLAS_ID: &str = "tacz:world";
pub const WORLD_SPRITE_SOURCE_ID: &str = "tacz:gunpack_world";

/// Largest side of a gun or attachment skin in the atlas. UVs are normalised, so shrinking is safe.
const SKIN_SIDE: u32 = 512;

/// The atlas name of the world sprite `key` (`gun_uv/tacz/...`, `fx/laser_beam`, ...).
pub fn sprite(key: &str) -> String {
    format!("tacz:gui/atlases/world/tacz/{}", key.trim_start_matches("tacz:"))
}

fn texture_key(kind: &str, texture: &ResourceId) -> String {
    format!("{kind}/{}/{}", texture.namespace(), texture.path().trim_start_matches('/'))
}

pub fn gun_skin(texture: &ResourceId) -> String {
    sprite(&texture_key("gun", texture))
}

pub fn attachment_skin(texture: &ResourceId) -> String {
    sprite(&texture_key("att", texture))
}

pub fn shell_skin(texture: &ResourceId) -> String {
    sprite(&texture_key("shell", texture))
}

pub fn flash_skin(texture: &ResourceId) -> String {
    sprite(&texture_key("flash", texture))
}

pub fn particle(identifier: &str, level: usize) -> String {
    sprite(&format!("fx/{}_{level}", identifier.replace(':', "_")))
}

/// Whether the current atlas holds `name`.
pub fn stitched(host: &dyn ClientHost, name: &str) -> bool {
    Identifier::parse(name).is_ok_and(|id| host.gui_sprite(&id).is_some())
}

type Sprites = BTreeMap<String, DecodedTexture>;

fn shrink(mut tex: DecodedTexture, side: u32) -> DecodedTexture {
    while tex.width > side || tex.height > side {
        tex = downscale_rgba_2x(&tex);
    }
    tex
}

fn add(sprites: &mut Sprites, key: String, tex: Option<DecodedTexture>) {
    if let Some(tex) = tex {
        sprites.insert(key, tex);
    }
}

/// Plain scope glass, and a thermal sight's dull grey screen: clear to 0.82 of the radius, black
/// from 0.97, nothing past the tube.
fn glass(colour: [u8; 3], veil: f32) -> DecodedTexture {
    const SIDE: u32 = 64;
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let d = |v: u32| (v as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
            let r = d(x).hypot(d(y));
            let edge = ((r - 0.82) / 0.15).clamp(0.0, 1.0);
            let edge = edge * edge;
            let alpha = if r > 1.06 { 0.0 } else { veil + edge * (255.0 - veil) };
            let [cr, cg, cb] = colour.map(|c| (c as f32 * (1.0 - edge) + 6.0 * edge) as u8);
            rgba.extend([cr, cg, cb, alpha as u8]);
        }
    }
    DecodedTexture { width: SIDE, height: SIDE, rgba }
}

/// White, opaque at the emitter (bottom row) and gone at the far end.
fn laser_beam() -> DecodedTexture {
    let rgba = (0..16u8).flat_map(|row| [255, 255, 255, 12 + row * 14].repeat(2)).collect();
    DecodedTexture { width: 2, height: 16, rgba }
}

/// The alpha steps of a particle strip: the draw API tints colour only.
fn particle_levels(sprites: &mut Sprites, def: &ParticleDef, tex: DecodedTexture) {
    let mut tex = tex;
    while tex.width > 1024 || tex.height > 128 {
        tex = downscale_rgba_2x(&tex);
    }
    for (level, alpha) in FX_ALPHA_LEVELS.iter().enumerate() {
        let mut rgba = tex.rgba.clone();
        for px in rgba.chunks_exact_mut(4) {
            if def.additive {
                // Additive blending saturates towards white over bright scenes; the draw API only
                // alpha-blends, so lift the colour to match the original's look.
                for c in &mut px[..3] {
                    *c = (*c as f32 + (255.0 - *c as f32) * 0.6) as u8;
                }
            }
            px[3] = (px[3] as f32 * alpha) as u8;
        }
        let key = format!("fx/{}_{level}", def.identifier.replace(':', "_"));
        sprites.insert(key, DecodedTexture { width: tex.width, height: tex.height, rgba });
    }
}

fn gather(assets: &mut ClientAssetStore, store: &GunPackStore) -> Sprites {
    let mut sprites = Sprites::new();
    add(&mut sprites, "fx/scope_glass".into(), Some(glass([12, 10, 4], 34.0)));
    add(&mut sprites, "fx/thermal_glass".into(), Some(glass([58, 58, 60], 196.0)));
    add(&mut sprites, "fx/laser_beam".into(), Some(laser_beam()));

    let displays: Vec<_> = store
        .guns_index
        .keys()
        .filter_map(|id| assets.resolve_gun_display(store, id).cloned())
        .collect();
    for display in &displays {
        if let Some(id) = &display.texture {
            let tex = assets.get_texture(id).map(|t| {
                if t.width > SKIN_SIDE || t.height > SKIN_SIDE {
                    resample_nearest(t, t.width.min(SKIN_SIDE), t.height.min(SKIN_SIDE))
                } else {
                    t.clone()
                }
            });
            add(&mut sprites, texture_key("gun", id), tex);
        }
        if let Some(id) = display.muzzle_flash.as_ref().and_then(|m| m.texture.as_ref()) {
            let tex = assets.get_texture(id).cloned().map(|t| shrink(t, 256));
            add(&mut sprites, texture_key("flash", id), tex);
        }
    }
    let attachments: Vec<ResourceId> = assets
        .attachment_displays
        .values()
        .filter_map(|d| d.texture.clone())
        .collect();
    for id in attachments {
        let tex = assets.get_texture(&id).cloned().map(|t| shrink(t, SKIN_SIDE));
        add(&mut sprites, texture_key("att", &id), tex);
    }
    let shells: Vec<ResourceId> = assets
        .ammo_displays
        .values()
        .filter_map(|a| a.shell.as_ref().and_then(|s| s.texture.clone()))
        .collect();
    for id in shells {
        let tex = assets.get_texture(&id).cloned();
        add(&mut sprites, texture_key("shell", &id), tex);
    }
    let particles: Vec<ParticleDef> = assets
        .particle_defs
        .iter()
        .filter_map(|(_, text)| ParticleDef::parse(text).ok())
        .collect();
    for def in &particles {
        let Ok(id) = ResourceId::parse(&def.texture) else { continue };
        if let Some(tex) = assets.get_texture(&id).cloned() {
            particle_levels(&mut sprites, def, tex);
        }
    }
    for (block, _) in crate::workbench::BENCHES {
        let name = block.trim_start_matches("tacz:");
        let Ok(id) = ResourceId::parse(&format!("tacz:block/uv/{name}")) else { continue };
        let tex = assets.get_texture(&id).cloned();
        add(&mut sprites, format!("bench/{name}"), tex);
    }
    sprites
}

/// Collects the gunpack textures of the 3D draws for [`WORLD_SPRITE_SOURCE_ID`].
pub fn collect_world_outputs(instance_dir: &Path) -> Vec<SpriteSourceOutput> {
    let tacz_dir = instance_dir.join("tacz");
    let store = crate::gunpack::meta::Version::parse(crate::gunpack::loader::DEFAULT_MC_VERSION)
        .ok()
        .and_then(|mc| GunPackStore::load_from_dir(&tacz_dir, &mc).ok());
    let mut assets = ClientAssetStore::default();
    assets.load_from_dir(&tacz_dir);
    // Without a gunpack the procedural sprites are still wanted.
    let store = store.unwrap_or_default();
    gather(&mut assets, &store)
        .into_iter()
        .filter_map(|(key, tex)| {
            Some(SpriteSourceOutput::Pixels {
                sprite: Identifier::from_parts("tacz", &key).ok()?,
                width: tex.width,
                height: tex.height,
                rgba: tex.rgba,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_sprite_names_match_the_atlas_and_are_identifiers() {
        let skin = ResourceId::parse("tacz:gun/uv/ak47").unwrap();
        assert_eq!(gun_skin(&skin), "tacz:gui/atlases/world/tacz/gun/tacz/gun/uv/ak47");
        assert_eq!(sprite("tacz:prop/target"), "tacz:gui/atlases/world/tacz/prop/target");
        for name in [gun_skin(&skin), particle("tacz:muzzle_flash", 2)] {
            assert!(Identifier::parse(&name).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_missing_gunpack_still_yields_the_procedural_sprites() {
        let sprites = gather(&mut ClientAssetStore::default(), &GunPackStore::default());
        for key in ["fx/scope_glass", "fx/thermal_glass", "fx/laser_beam"] {
            assert!(sprites.contains_key(key), "{key}");
        }
    }
}
