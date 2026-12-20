//! End-to-end Sprint 4 QA tests across all 70 guns in `tools/guns.txt`, embedded UI assets,
//! `text_show` displays, and gameplay edge cases (`30+1`, reload cancel, `allow_ammo_unload`,
//! survival recipes).

use std::path::Path;

use crate::client_render::animation::parse_bedrock_animations;
use crate::client_render::bedrock_geo::{bake_model, parse_bedrock_geo};
use crate::client_render::crosshair::{CROSSHAIR_TYPES, crosshair_png_bytes};
use crate::client_render::display_data::{ClientAssetStore, DecodedTexture};
use crate::client_render::hud::HUD_ICON_ASSETS;
use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::reload_bolt::{ReloadStartResult, cancel_reload, effective_max_ammo, try_reload};
use crate::gun_fsm::service::{FsmOutput, GunFsmService};
use crate::gun_fsm::shoot::ShootResult;
use crate::gun_fsm::shooter_state::{ReloadState, ShooterState};
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::{BoltType, GunData};
use crate::gunpack::jsonc::from_jsonc_str;
use crate::gunpack::meta::Version;
use crate::gunpack::store::GunPackStore;

const REF_TACZ_DIR: &str = r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz";

#[test]
fn all_extracted_crosshair_and_hud_pngs_decode() {
    for name in CROSSHAIR_TYPES {
        let bytes = crosshair_png_bytes(name).unwrap_or_else(|| panic!("missing crosshair {name}"));
        let tex = DecodedTexture::decode_png(bytes)
            .unwrap_or_else(|e| panic!("crosshair {name} decode failed: {e}"));
        assert!(tex.width > 0 && tex.height > 0, "empty crosshair {name}");
    }
    for (id, bytes) in HUD_ICON_ASSETS {
        let tex = DecodedTexture::decode_png(bytes)
            .unwrap_or_else(|e| panic!("hud icon {id} decode failed: {e}"));
        assert!(tex.width > 0 && tex.height > 0, "empty hud icon {id}");
    }
}

#[test]
fn closed_bolt_chamber_30_plus_1_and_reload_cancel() {
    let gd: GunData = from_jsonc_str(
        r#"{
            "ammo": "tacz:762x39",
            "ammo_amount": 30,
            "bolt": "closed_bolt",
            "rpm": 600,
            "bullet": { "damage": 9.0, "speed": 250.0 },
            "fire_mode": ["auto"],
            "reload": {
                "type": "magazine",
                "feed": { "empty": 1.0, "tactical": 0.8 },
                "cooldown": { "empty": 1.2, "tactical": 1.0 }
            }
        }"#,
    )
    .unwrap();
    let store = GunPackStore::default();
    let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gd);
    assert_eq!(gd.bolt, BoltType::ClosedBolt);
    assert_eq!(item.ammo_count, 30);
    assert!(item.has_bullet_in_barrel);

    let cache = AttachmentCacheProperty::recompute(&gd, &item, &store, None).unwrap();
    let fsm = GunFsmService::default();
    let mut state = ShooterState::default();

    // Shoot 1 round -> chamber consumed & replaced by mag round (29 mag + 1 barrel = 30).
    let (res, out) = fsm.try_shoot(1000, 1000, &gd, &cache, &mut item, &mut state);
    assert_eq!(res, ShootResult::Success);
    assert!(out.iter().any(|o| matches!(o, FsmOutput::SpawnBullet(_))));
    assert_eq!(item.ammo_count, 29);
    assert!(item.has_bullet_in_barrel);

    // Start tactical reload, then cancel (e.g. weapon switch).
    let max = effective_max_ammo(&gd, &item, Some(&store));
    assert_eq!(
        try_reload(1200, 60, max, cache.rpm, &gd, &item, &mut state),
        ReloadStartResult::StartedTactical
    );
    assert!(cancel_reload(&mut state));
    assert_eq!(state.reload_state, ReloadState::NotReloading);
    assert_eq!(item.ammo_count, 29);
}

#[test]
fn qa_all_70_guns_load_bake_animate_and_shoot() {
    let tacz_dir = Path::new(REF_TACZ_DIR);
    if !tacz_dir.is_dir() {
        return;
    }
    let guns_txt = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/guns.txt"))
        .expect("tools/guns.txt must exist");
    let gun_names: Vec<&str> = guns_txt
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(gun_names.len(), 70, "expected 70 guns in tools/guns.txt");

    let store = GunPackStore::load_from_dir(tacz_dir, &Version::parse("1.21.1").unwrap())
        .expect("reference tacz_default_gun must load");
    let mut assets = ClientAssetStore::default();
    assets.load_from_dir(tacz_dir);
    let fsm = GunFsmService::default();

    let mut unload_enabled = 0usize;
    let mut text_show_guns = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for name in gun_names {
        let gun_id = ResourceId::parse(&format!("tacz:{name}")).unwrap();
        let Some(gd) = store.get_gun_data(&gun_id) else {
            failures.push(format!("{name}: missing gun data"));
            continue;
        };
        if gd.allow_ammo_unload {
            unload_enabled += 1;
        }
        let Some(disp) = assets.resolve_gun_display(&store, &gun_id).cloned() else {
            failures.push(format!("{name}: missing gun display"));
            continue;
        };
        if !disp.text_show.is_empty() {
            text_show_guns += 1;
        }
        // Geo model parse + bake
        let Some(model_id) = disp.model.as_ref() else {
            failures.push(format!("{name}: missing model id"));
            continue;
        };
        match assets.read_geo_json(model_id) {
            Some(geo_src) => match parse_bedrock_geo(&geo_src) {
                Ok(geo) => {
                    let baked = bake_model(&geo);
                    if baked.bones.is_empty() {
                        failures.push(format!("{name}: baked model has 0 bones"));
                    }
                }
                Err(e) => failures.push(format!("{name}: geo parse error: {e}")),
            },
            None => failures.push(format!("{name}: geo file not found ({model_id})")),
        }
        // UV texture decode
        if let Some(tex_id) = disp.texture.as_ref() {
            if assets.get_texture(tex_id).is_none() {
                failures.push(format!("{name}: texture decode failed ({tex_id})"));
            }
        } else {
            failures.push(format!("{name}: missing texture id"));
        }
        // Animation JSON parse (when specified)
        if let Some(anim_id) = disp.animation.as_ref() {
            match assets.read_animation_json(anim_id) {
                Some(txt) => {
                    if let Err(e) = parse_bedrock_animations(&txt) {
                        failures.push(format!("{name}: animation parse error: {e}"));
                    }
                }
                None => failures.push(format!("{name}: animation missing ({anim_id})")),
            }
        }
        // Init + attachment cache + basic shot
        let mut item = GunItemState::new_for_gun(gun_id.clone(), gd);
        let cache = match AttachmentCacheProperty::recompute(gd, &item, &store, None) {
            Ok(c) => c,
            Err(e) => {
                failures.push(format!("{name}: attachment cache error: {e}"));
                continue;
            }
        };
        let mut st = ShooterState::default();
        if gd.reload.fed_from_inventory() {
            item.ammo_count = 1;
        }
        let (res, out) = fsm.try_shoot(1000, 1000, gd, &cache, &mut item, &mut st);
        if res != ShootResult::Success || !out.iter().any(|o| matches!(o, FsmOutput::SpawnBullet(_))) {
            failures.push(format!("{name}: shoot failed ({res:?})"));
        }
    }

    assert!(
        failures.is_empty(),
        "QA failures across {} guns:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(unload_enabled >= 68, "expected >=68 guns with allow_ammo_unload, got {unload_enabled}");
    assert_eq!(text_show_guns, 4, "expected 4 guns with text_show (ak47, minigun, rpk, type_81)");

    // Survival recipes sanity check
    assert!(store.recipes.len() >= 199);
    for (rid, r) in &store.recipes {
        assert!(r.result.id.is_some(), "recipe {rid} missing result id");
        assert!(!r.materials.is_empty(), "recipe {rid} has empty materials");
    }
}
