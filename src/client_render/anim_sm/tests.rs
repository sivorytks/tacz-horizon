use super::*;
use crate::client_render::animation::parse_bedrock_animations;
use crate::client_render::display_data::ClientAssetStore;
use crate::gunpack::meta::Version;
use crate::gunpack::store::GunPackStore;
use std::path::Path;

const REF: &str = r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz";

fn load_scripts(dir: &Path) -> BTreeMap<ResourceId, String> {
    let mut out = BTreeMap::new();
    let Ok(packs) = std::fs::read_dir(dir) else { return out };
    for pack in packs.flatten() {
        let Ok(nss) = std::fs::read_dir(pack.path().join("assets")) else { continue };
        for ns in nss.flatten() {
            let Ok(files) = std::fs::read_dir(ns.path().join("scripts")) else { continue };
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if let Some(stem) = name.strip_suffix(".lua") {
                    if let (Ok(id), Ok(src)) = (
                        ResourceId::new(ns.file_name().to_string_lossy().to_string(), stem),
                        std::fs::read_to_string(f.path()),
                    ) {
                        out.insert(id, src);
                    }
                }
            }
        }
    }
    out
}

fn clip_lengths(assets: &mut ClientAssetStore, anim: Option<&ResourceId>, kind: Option<&str>) -> HashMap<String, f32> {
    let mut out = HashMap::new();
    let mut add = |id: ResourceId| {
        if let Some(txt) = assets.read_animation_json(&id)
            && let Ok(file) = parse_bedrock_animations(&txt)
        {
            for (k, v) in file.animations {
                out.entry(k).or_insert(v.animation_length);
            }
        }
    };
    if let Some(a) = anim {
        add(a.clone());
    }
    let def = if kind == Some("pistol") { "tacz:pistol_default" } else { "tacz:rifle_default" };
    if kind.is_some() {
        add(ResourceId::parse(def).unwrap());
    }
    out
}

/// Every reference gun's own state machine script must load and run on the Lua host.
#[test]
fn every_reference_gun_state_machine_runs() {
    let dir = Path::new(REF);
    if !dir.is_dir() {
        return;
    }
    let store = GunPackStore::load_from_dir(dir, &Version::parse("1.21.1").unwrap()).unwrap();
    let mut assets = ClientAssetStore::default();
    assets.load_from_dir(dir);
    let scripts = load_scripts(dir);
    assert!(scripts.len() >= 50, "scripts found: {}", scripts.len());
    let mut failures = Vec::new();
    for gun_id in store.guns_index.keys() {
        let Some(disp) = assets.resolve_gun_display(&store, gun_id).cloned() else {
            failures.push(format!("{gun_id}: no display"));
            continue;
        };
        let entry = disp
            .state_machine
            .clone()
            .unwrap_or_else(|| ResourceId::parse("tacz:default_state_machine").unwrap());
        let lengths = clip_lengths(&mut assets, disp.animation.as_ref(), disp.use_default_animation.as_deref());
        let params = store
            .get_gun_data(gun_id)
            
            .map(|_| disp.state_machine_param.clone().unwrap_or_default())
            .unwrap_or_default();
        let mut sm = match AnimSm::new(&scripts, &entry, lengths, &params, &SmEnv::default()) {
            Ok(sm) => sm,
            Err(e) => {
                failures.push(format!("{gun_id} ({entry}): load: {e}"));
                continue;
            }
        };
        sm.set_env(&SmEnv {
            fire_mode: 2,
            ammo: 10,
            max_ammo: 30,
            bullet_in_barrel: true,
            has_ammo_to_consume: true,
            put_away_time: 0.5,
            on_ground: true,
            ..Default::default()
        });
        let mut ok = true;
        for input in ["draw", "idle"] {
            if let Err(e) = sm.trigger(input) {
                failures.push(format!("{gun_id}: trigger {input}: {e}"));
                ok = false;
            }
        }
        let mut last = SmOutput::default();
        for _ in 0..90 {
            match sm.update(1.0 / 30.0) {
                Ok(o) => last = o,
                Err(e) => {
                    failures.push(format!("{gun_id}: update: {e}"));
                    ok = false;
                    break;
                }
            }
        }
        let _ = (ok, last); // some guns (e.g. hk_mk23) legitimately have no idle clip: bind pose
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn debug_one_gun() {
    let dir = Path::new(REF);
    if !dir.is_dir() {
        return;
    }
    let Ok(which) = std::env::var("SM_GUN") else { return };
    let store = GunPackStore::load_from_dir(dir, &Version::parse("1.21.1").unwrap()).unwrap();
    let mut assets = ClientAssetStore::default();
    assets.load_from_dir(dir);
    let scripts = load_scripts(dir);
    let gun_id = ResourceId::parse(&which).unwrap();
    let disp = assets.resolve_gun_display(&store, &gun_id).cloned().unwrap();
    let entry = disp.state_machine.clone().unwrap();
    let lengths = clip_lengths(&mut assets, disp.animation.as_ref(), disp.use_default_animation.as_deref());
    println!("entry {entry} clips {}", lengths.len());
    let params = serde_json::to_value(&store.get_gun_data(&gun_id).unwrap().script_param).unwrap();
    let mut sm = AnimSm::new(&scripts, &entry, lengths, &params, &SmEnv::default()).unwrap();
    sm.set_env(&SmEnv { fire_mode: 2, ammo: 10, max_ammo: 30, bullet_in_barrel: true, has_ammo_to_consume: true, put_away_time: 0.5, on_ground: true, ..Default::default() });
    println!("trigger draw: {:?}", sm.trigger("draw"));
    for i in 0..60 {
        let o = sm.update(1.0 / 30.0).unwrap();
        if i % 15 == 0 {
            println!("t={} tracks={:?}", i, o.tracks.iter().map(|t| (t.line, t.idx, t.name.clone(), t.time)).collect::<Vec<_>>());
        }
    }
}

#[test]
fn inspect_interruptions_and_edge_cases() {
    use crate::client_render::anim_fsm::{GunAnimState, GunAnimationStateContext};
    let dir = Path::new(REF);
    if !dir.is_dir() {
        return;
    }
    let store = GunPackStore::load_from_dir(dir, &Version::parse("1.21.1").unwrap()).unwrap();
    let mut assets = ClientAssetStore::default();
    assets.load_from_dir(dir);
    let scripts = load_scripts(dir);

    let make_ctx = |gun_str: &str, assets: &mut ClientAssetStore| -> GunAnimationStateContext {
        let gun_id = ResourceId::parse(gun_str).unwrap();
        let disp = assets.resolve_gun_display(&store, &gun_id).cloned().unwrap();
        let clips = disp
            .animation
            .as_ref()
            .and_then(|id| assets.read_animation_json(id))
            .and_then(|txt| parse_bedrock_animations(&txt).ok())
            .unwrap_or_default();
        let fallback = disp
            .use_default_animation
            .as_deref()
            .and_then(|kind| {
                let s = if kind == "pistol" { "tacz:pistol_default" } else { "tacz:rifle_default" };
                ResourceId::parse(s).ok()
            })
            .and_then(|id| assets.read_animation_json(&id))
            .and_then(|txt| parse_bedrock_animations(&txt).ok());
        let mut ctx = GunAnimationStateContext::default();
        ctx.set_clips(clips, fallback);
        let entry = disp
            .state_machine
            .clone()
            .unwrap_or_else(|| ResourceId::parse("tacz:default_state_machine").unwrap());
        let params = disp.state_machine_param.clone().unwrap_or_default();
        assert!(ctx.attach_state_machine(&scripts, &entry, &params));
        ctx.env.fire_mode = 1;
        ctx.env.ammo = 15;
        ctx.env.max_ammo = 30;
        ctx.env.bullet_in_barrel = true;
        ctx.env.has_ammo_to_consume = true;
        ctx.env.put_away_time = 0.4;
        ctx.env.on_ground = true;
        ctx.trigger_draw();
        for _ in 0..40 {
            ctx.tick(1.0 / 30.0);
        }
        ctx
    };

    for gun in ["tacz:ak47", "tacz:glock_17", "tacz:m4a1"] {
        // 1. draw -> inspect -> put_away: put_away track must survive inspect.exit() and finish.
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        assert!(ctx.is_inspecting(), "{gun} should enter inspect");
        assert!(ctx.hide_crosshair, "{gun} should hide crosshair during inspect");
        ctx.put_away_limit_s = Some(0.4);
        assert!(ctx.trigger_put_away(), "{gun} trigger_put_away failed");
        ctx.tick(0.01);
        assert_eq!(ctx.state, GunAnimState::PutAway, "{gun} must be PutAway");
        assert!(
            ctx.tracks.iter().any(|t| t.name.starts_with("put_away")),
            "{gun} put_away track was wiped by inspect.exit(): {:?}",
            ctx.tracks
        );
        for _ in 0..25 {
            ctx.tick(1.0 / 30.0);
        }
        assert!(ctx.runner.finished, "{gun} put_away did not finish");
        assert!(!ctx.hide_crosshair, "{gun} crosshair still hidden after put_away");

        // 2. draw -> inspect -> reload: reload track must survive inspect.exit().
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        ctx.trigger_reload(false);
        ctx.tick(0.02);
        assert!(
            ctx.tracks.iter().any(|t| t.name.starts_with("reload")),
            "{gun} reload track was wiped: {:?}",
            ctx.tracks
        );
        assert!(!ctx.hide_crosshair, "{gun} crosshair hidden during reload");

        // 3. draw -> inspect -> shoot: stops inspect & restores crosshair.
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        ctx.trigger_shoot();
        ctx.tick(0.02);
        assert!(!ctx.is_inspecting(), "{gun} shoot must interrupt inspect");
        assert!(!ctx.hide_crosshair, "{gun} shoot must restore crosshair");

        // 4. draw -> inspect -> aim_interrupt: stops inspect & restores crosshair.
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        assert!(ctx.interrupt_inspect_for_aim());
        ctx.tick(0.02);
        assert!(!ctx.is_inspecting(), "{gun} aim must interrupt inspect");
        assert!(!ctx.hide_crosshair, "{gun} aim must restore crosshair");

        // 5. draw -> inspect -> fire_select (AK-47 explicitly interrupts inspect).
        if gun == "tacz:ak47" {
            let mut ctx = make_ctx(gun, &mut assets);
            ctx.trigger_inspect(false);
            ctx.tick(0.05);
            ctx.trigger_fire_select();
            ctx.tick(0.02);
            assert!(!ctx.is_inspecting(), "ak47 fire_select must interrupt inspect");
            assert!(!ctx.hide_crosshair);
        }

        // 6. draw -> inspect -> run: must not panic and must keep hiding crosshair while inspecting.
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        ctx.set_movement("run");
        ctx.tick(0.05);
        assert!(ctx.is_inspecting(), "{gun} should stay inspecting when sprinting");
        assert!(ctx.hide_crosshair);

        // 7. Rapid 10x shoot: findIdleTrack must never return nil or panic.
        let mut ctx = make_ctx(gun, &mut assets);
        for _ in 0..10 {
            ctx.trigger_shoot();
            ctx.tick(0.02);
        }
        assert!(ctx.sm.0.is_some(), "{gun} lua state machine panicked during rapid shoot");

        // 8. Stale sub-epsilon ADS spring tail must not abort inspect, and cancel_inspect stops immediately during 0.2s transition.
        let mut ctx = make_ctx(gun, &mut assets);
        ctx.env.aiming = false;
        ctx.env.aim_progress = 0.002;
        ctx.trigger_inspect(false);
        ctx.tick(0.05);
        assert!(ctx.is_inspecting(), "{gun} inspect must survive stale <= 0.005 aim tail");
        assert!(ctx.cancel_inspect(), "{gun} cancel_inspect should succeed");
        ctx.tick(0.02);
        assert!(!ctx.is_inspecting(), "{gun} cancel_inspect must stop even inside 0.2s transition");
        assert!(!ctx.hide_crosshair, "{gun} cancel_inspect must restore crosshair");
    }
}

#[test]
fn fire_mode_constants_match_the_numbers_sent_to_lua() {
    // Without these, scripts that compare `getFireMode()` with `SEMI` never pose the gun.
    for (name, value) in [("AUTO", 1), ("SEMI", 2), ("BURST", 3)] {
        assert!(super::prelude::PRELUDE.contains(&format!("\n{name} = {value}")), "{name}");
    }
}

#[test]
fn ammo_particle_trail_parses_from_json() {
    let raw = r#"{"particle":{"name":"campfire_signal_smoke","delta":[0,0,0],"speed":0.005,"life_time":100,"count":10}}"#;
    let disp: crate::client_render::display_data::AmmoDisplay = serde_json::from_str(raw).unwrap();
    let p = disp.particle.expect("particle should parse");
    assert_eq!(p.name, "campfire_signal_smoke");
    assert_eq!(p.count, 10);
    assert!((p.speed - 0.005).abs() < 1e-6);
}


