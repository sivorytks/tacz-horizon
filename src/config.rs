//! TaCZ options (`tacz-client.toml` / `tacz-common.toml` of the original), shown on the mod's page
//! in Options > Mods. The integrated server runs in the same process, so it reads the same values;
//! a dedicated server reads `config/tacz-common.toml`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mod_api::{ClientHost, Registrar, SettingSpec};

pub struct Flag {
    pub key: &'static str,
    value: AtomicBool,
    default: bool,
    category: &'static str,
}

impl Flag {
    const fn new(key: &'static str, default: bool, category: &'static str) -> Self {
        Self { key, value: AtomicBool::new(default), default, category }
    }
    pub fn get(&self) -> bool {
        self.value.load(Ordering::Relaxed)
    }
}

/// A slider; the value is kept as `f32` bits.
pub struct Number {
    pub key: &'static str,
    bits: AtomicU32,
    default: f32,
    min: f32,
    max: f32,
    step: f32,
    category: &'static str,
}

impl Number {
    const fn new(key: &'static str, default: f32, min: f32, max: f32, step: f32, category: &'static str) -> Self {
        Self { key, bits: AtomicU32::new(default.to_bits()), default, min, max, step, category }
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.bits.load(Ordering::Relaxed))
    }
    fn set(&self, v: f32) {
        self.bits.store(v.clamp(self.min, self.max).to_bits(), Ordering::Relaxed);
    }
}

const KEYS: &str = "tacz.config.category.key";
const RENDER: &str = "tacz.config.category.render";
const GUN: &str = "tacz.config.category.gun";
const AMMO: &str = "tacz.config.category.ammo";

pub static HOLD_TO_AIM: Flag = Flag::new("hold_to_aim", true, KEYS);
pub static AUTO_RELOAD: Flag = Flag::new("auto_reload", false, KEYS);
pub static GUN_HUD: Flag = Flag::new("gun_hud_enable", true, RENDER);
pub static KILL_AMOUNT_ENABLE: Flag = Flag::new("kill_amount_enable", true, RENDER);
pub static MUZZLE_SMOKE: Flag = Flag::new("render_muzzle_smoke", true, RENDER);
pub static BULLET_TRACER: Flag = Flag::new("first_person_bullet_tracer_enable", true, RENDER);
pub static HIT_PARTICLES: Flag = Flag::new("hit_particle_enable", true, RENDER);
/// Original TaCZ `GunConfig.CreativePlayerConsumeAmmo` defaults to `true`: magazine depletes on
/// shot while Creative reserve remains infinite on reload.
pub static CREATIVE_CONSUMES_AMMO: Flag = Flag::new("creative_player_consume_ammo", true, GUN);
pub static AUTO_DOWNLOAD_DEFAULT_PACK: Flag = Flag::new("auto_download_default_pack", true, GUN);
pub static ENABLE_CRAWL: Flag = Flag::new("enable_crawl", true, GUN);
pub static DESTROY_GLASS: Flag = Flag::new("destroy_glass", true, AMMO);
pub static DESTROY_BLOCKS: Flag = Flag::new("explosive_ammo_destroys_blocks", true, AMMO);
pub static EXPLOSIVE_AMMO_FIRE: Flag = Flag::new("explosive_ammo_fire", false, AMMO);
pub static EXPLOSION_KNOCKBACK: Flag = Flag::new("explosive_ammo_knock_back", true, AMMO);
pub static IGNITE_ENTITY: Flag = Flag::new("ignite_entity", true, AMMO);
pub static IGNITE_BLOCK: Flag = Flag::new("ignite_block", true, AMMO);
pub static ENABLE_GUN_SOUND_ANGER: Flag = Flag::new("enable_gun_sound_anger", true, GUN);
pub static ENABLE_BULLET_DAMAGE_IGNORE_LIST: Flag =
    Flag::new("enable_bullet_damage_ignore_list", false, AMMO);
pub static IGNORE_TEAM_FRIENDLY_FIRE: Flag =
    Flag::new("ignore_team_friendly_fire", false, AMMO);
pub static DEBUG_MODE: Flag = Flag::new("debug_mode", false, GUN);
pub static OVERWRITE_PACK: Flag = Flag::new("overwrite_pack", false, GUN);
/// Verified `GunConfig.java` / `AmmoConfig.java` / `SyncConfig.java` default constants from TaCZ 1.2.0.
pub const DEFAULT_GUN_FIRE_SOUND_DISTANCE: i32 = 64;
pub const DEFAULT_GUN_SILENCE_SOUND_DISTANCE: i32 = 16;
pub const DEFAULT_GUN_OTHER_SOUND_DISTANCE: i32 = 16;
pub const DEFAULT_GUN_SOUND_NEUTRAL_MOB_ANGER_DISTANCE: i32 = 24;
pub const DEFAULT_GUN_SOUND_HOSTILE_MOB_ANGER_DISTANCE: i32 = 32;
pub const EXPLOSIVE_AMMO_VISIBLE_DISTANCE: f64 = 192.0;
pub const DEFAULT_BULLET_DAMAGE_IGNORE_LIST: &[&str] = &[
    "minecraft:painting",
    "minecraft:item_frame",
    "minecraft:glow_item_frame",
];
pub const DEFAULT_CRAWL_MAX_UP_ANGLE: f32 = 45.0;
pub const DEFAULT_CRAWL_MAX_DOWN_ANGLE: f32 = 30.0;
pub const DEFAULT_BULLET_HIT_BLOCK_EFFECT_SEND_DISTANCE: i32 = 128;
pub const DEFAULT_WEIGHT_SPEED_MULTIPLIER: f32 = 0.015;
pub const DEFAULT_AMMO_BOX_STACK_SIZE: i32 = 3;
pub const DEFAULT_DESTROY_BLOCK_HARDNESS_THRESHOLD: f32 = 1.0;
pub const DEFAULT_DESTROY_BLOCKS: &[&str] = &["#c:glass_blocks", "#c:glass_panes"];

pub static DEFAULT_TABLE_LIMIT: Flag = Flag::new("defaultTableLimit", true, GUN);
pub static SERVER_SHOOT_NETWORK_CHECK: Flag = Flag::new("serverShootNetworkCheck", true, GUN);
pub static SERVER_SHOOT_COOLDOWN_CHECK: Flag = Flag::new("serverShootCooldownCheck", true, GUN);

pub static HIT_MARKER_START: Number = Number::new("hit_market_start_position", 4.0, 1.0, 16.0, 1.0, RENDER);
/// Index into `CrosshairType::ALL` (0 = `empty`, 1 = `dot_1`, ..., 21 = `trident_2`).
/// Original TaCZ 1.2.0 `RenderConfig.CROSSHAIR_TYPE` defaults to `DOT_1` (1).
pub static CROSSHAIR_TYPE: Number = Number::new("crosshair_type", 1.0, 0.0, 21.0, 1.0, RENDER);
pub static KILL_AMOUNT_DURATION_SECOND: Number =
    Number::new("kill_amount_duration_second", 3.0, 0.5, 15.0, 0.5, RENDER);
pub static DAMAGE_MULTIPLIER: Number = Number::new("damage_base_multiplier", 1.0, 0.0, 5.0, 0.1, GUN);
pub static HEADSHOT_MULTIPLIER: Number = Number::new("head_shot_base_multiplier", 1.0, 0.0, 5.0, 0.1, GUN);
pub static ARMOR_IGNORE_MULTIPLIER: Number =
    Number::new("armor_ignore_base_multiplier", 1.0, 0.0, 5.0, 0.1, GUN);
pub static BULLET_SPEED: Number = Number::new("global_speed_modifier", 2.0, 0.1, 20.0, 0.1, AMMO);

const FLAGS: [&Flag; 24] = [
    &HOLD_TO_AIM, &AUTO_RELOAD, &GUN_HUD, &KILL_AMOUNT_ENABLE, &MUZZLE_SMOKE, &BULLET_TRACER,
    &HIT_PARTICLES, &CREATIVE_CONSUMES_AMMO, &AUTO_DOWNLOAD_DEFAULT_PACK, &ENABLE_CRAWL,
    &DESTROY_GLASS, &DESTROY_BLOCKS, &EXPLOSIVE_AMMO_FIRE, &EXPLOSION_KNOCKBACK,
    &IGNITE_ENTITY, &IGNITE_BLOCK, &ENABLE_GUN_SOUND_ANGER, &ENABLE_BULLET_DAMAGE_IGNORE_LIST,
    &IGNORE_TEAM_FRIENDLY_FIRE, &DEBUG_MODE, &OVERWRITE_PACK, &DEFAULT_TABLE_LIMIT,
    &SERVER_SHOOT_NETWORK_CHECK, &SERVER_SHOOT_COOLDOWN_CHECK,
];
const NUMBERS: [&Number; 7] = [
    &HIT_MARKER_START, &CROSSHAIR_TYPE, &KILL_AMOUNT_DURATION_SECOND, &DAMAGE_MULTIPLIER,
    &HEADSHOT_MULTIPLIER, &ARMOR_IGNORE_MULTIPLIER, &BULLET_SPEED,
];

pub fn register(r: &mut dyn Registrar) {
    let label = |key: &str| format!("tacz.config.{key}");
    let mut add = |spec: SettingSpec, key: &str, category: &str| {
        let tooltip = format!("tacz.config.{key}.desc");
        match r.register_setting(spec.tooltip(tooltip)) {
            Ok(()) => {
                let _ = r.categorize_setting(key, category);
            }
            Err(e) => log::warn!("[tacz] setting '{key}': {e}"),
        }
    };
    for f in FLAGS {
        add(SettingSpec::toggle(f.key, label(f.key), f.default), f.key, f.category);
    }
    for n in NUMBERS {
        let spec = SettingSpec::range(
            n.key,
            label(n.key),
            n.min as f64,
            n.max as f64,
            n.step as f64,
            n.default as f64,
        );
        add(spec, n.key, n.category);
    }
}

/// Copies the player's choices; called every client tick so edits apply at once.
pub fn refresh(host: &dyn ClientHost) {
    for f in FLAGS {
        if let Some(v) = host.setting_bool(f.key) {
            f.value.store(v, Ordering::Relaxed);
        }
    }
    for n in NUMBERS {
        if let Some(v) = host.setting_f64(n.key) {
            n.set(v as f32);
        }
    }
}

/// Reads `key = value` lines of `config/tacz-common.toml`, writing the defaults when it is missing.
pub fn load_server_file(instance_dir: &Path) {
    let path = instance_dir.join("config").join("tacz-common.toml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        let mut out = String::from("# TaCZ (Horizon port) server options\n");
        for f in FLAGS {
            out.push_str(&format!("{} = {}\n", f.key, f.default));
        }
        for n in NUMBERS {
            out.push_str(&format!("{} = {:?}\n", n.key, n.default));
        }
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(instance_dir));
        let _ = std::fs::write(&path, out);
        return;
    };
    apply_text(&text);
}

fn apply_text(text: &str) {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if let Some(f) = FLAGS.iter().find(|f| f.key == key) {
            if let Ok(v) = value.parse() {
                f.value.store(v, Ordering::Relaxed);
            }
        } else if let Some(n) = NUMBERS.iter().find(|n| n.key == key)
            && let Ok(v) = value.parse()
        {
            n.set(v);
        }
    }
}

/// Looks up a boolean config flag by exact or case-insensitive key.
pub fn find_flag(key: &str) -> Option<&'static Flag> {
    FLAGS
        .iter()
        .copied()
        .find(|f| f.key == key || f.key.eq_ignore_ascii_case(key))
}

/// Sets a boolean config flag at runtime, returning the canonical key if found.
pub fn set_flag_by_key(key: &str, value: bool) -> Option<&'static str> {
    let flag = find_flag(key)?;
    flag.value.store(value, Ordering::Relaxed);
    Some(flag.key)
}

/// Returns all boolean config flags and their current values.
pub fn list_flags() -> Vec<(&'static str, bool)> {
    FLAGS.iter().map(|f| (f.key, f.get())).collect()
}
