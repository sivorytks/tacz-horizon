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
        let mut sm = match AnimSm::new(&scripts, &entry, lengths, &params) {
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
    let mut sm = AnimSm::new(&scripts, &entry, lengths, &params).unwrap();
    sm.set_env(&SmEnv { fire_mode: 2, ammo: 10, max_ammo: 30, bullet_in_barrel: true, has_ammo_to_consume: true, put_away_time: 0.5, on_ground: true, ..Default::default() });
    println!("trigger draw: {:?}", sm.trigger("draw"));
    for i in 0..60 {
        let o = sm.update(1.0 / 30.0).unwrap();
        if i % 15 == 0 {
            println!("t={} tracks={:?}", i, o.tracks.iter().map(|t| (t.line, t.idx, t.name.clone(), t.time)).collect::<Vec<_>>());
        }
    }
}
