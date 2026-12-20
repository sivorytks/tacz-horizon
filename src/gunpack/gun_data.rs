//! Gun index and gameplay data schemas (`index/guns/*.json` and `data/guns/*.json`).

use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::ResourceId;
use super::item_data::AttachmentType;

/// Entry from `data/<ns>/index/guns/<id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunIndex {
    pub name: String,
    pub display: ResourceId,
    pub data: ResourceId,
    #[serde(default)]
    pub tooltip: Option<String>,
    #[serde(rename = "type")]
    pub gun_type: String,
    #[serde(default = "default_item_type")]
    pub item_type: String,
    #[serde(default)]
    pub sort: i32,
}

fn default_item_type() -> String {
    "modern_kinetic".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_one_u32() -> u32 {
    1
}

/// `BulletData.java:29`: default incendiary entity burn duration in ticks (`2` ticks, not seconds).
fn default_ignite_entity_time() -> u32 {
    2
}

fn default_friction() -> f32 {
    0.01
}

fn default_tracer_interval() -> i32 {
    -1
}

fn default_ammo_amount() -> u32 {
    30
}

fn default_rpm() -> u32 {
    300
}

fn default_draw_time() -> f32 {
    0.4
}

fn default_put_away_time() -> f32 {
    0.4
}

fn default_aim_time() -> f32 {
    0.2
}

fn default_sprint_time() -> f32 {
    0.2
}

fn default_crawl_recoil() -> f32 {
    0.5
}

fn default_hurt_bob() -> f32 {
    0.05
}

fn default_neg_one_f32() -> f32 {
    -1.0
}

fn default_burst_count() -> u32 {
    3
}

fn default_burst_bpm() -> u32 {
    200
}

fn default_charge_inc() -> f32 {
    0.2
}

fn default_charge_dec() -> f32 {
    0.5
}

fn default_charge_threshold() -> f32 {
    0.6
}

fn default_melee_anim() -> String {
    "melee_push".to_owned()
}

fn default_melee_range_angle() -> f32 {
    30.0
}

fn default_melee_knockback() -> f32 {
    0.2
}

fn default_melee_prep() -> f32 {
    0.1
}

fn default_heat_max() -> f32 {
    100.0
}

fn default_heat_per_shot() -> f32 {
    3.0
}

fn default_cooling_delay() -> u64 {
    1000
}

fn default_over_heat_time() -> u64 {
    3000
}

/// Entry from `data/<ns>/data/guns/<id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunData {
    pub ammo: ResourceId,
    #[serde(default = "default_ammo_amount")]
    pub ammo_amount: u32,
    #[serde(default)]
    pub extended_mag_ammo_amount: Option<Vec<u32>>,
    #[serde(default)]
    pub allow_ammo_unload: bool,
    #[serde(default)]
    pub script: Option<ResourceId>,
    #[serde(default)]
    pub script_param: HashMap<String, serde_json::Value>,
    #[serde(default = "default_true")]
    pub can_crawl: bool,
    #[serde(default = "default_true")]
    pub can_slide: bool,
    /// Optional delayed-trigger / hammer-charge configuration (e.g. `rhino357`, `taurus500`).
    #[serde(default)]
    pub charging: Option<HashMap<FireMode, ChargingData>>,
    #[serde(default)]
    pub bolt: BoltType,
    #[serde(default = "default_rpm")]
    pub rpm: u32,
    pub bullet: BulletData,
    #[serde(default)]
    pub fire_sound: FireSoundData,
    #[serde(default)]
    pub reload: ReloadData,
    #[serde(default = "default_draw_time")]
    pub draw_time: f32,
    #[serde(default = "default_put_away_time")]
    pub put_away_time: f32,
    #[serde(default = "default_aim_time")]
    pub aim_time: f32,
    #[serde(default = "default_sprint_time")]
    pub sprint_time: f32,
    /// `GunData.java:56-57`: total manual bolt-action time in seconds (default `0.0`).
    #[serde(default)]
    pub bolt_action_time: f32,
    /// `GunData.java:58-59`: manual bolt chamber feed time in seconds (`-1.0` = `bolt_action_time`).
    #[serde(default = "default_neg_one_f32")]
    pub bolt_feed_time: f32,
    #[serde(default)]
    pub weight: f32,
    #[serde(default)]
    pub movement_speed: MovementSpeedData,
    #[serde(default)]
    pub fire_mode: Vec<FireMode>,
    #[serde(default)]
    pub fire_mode_adjust: HashMap<FireMode, FireModeAdjustData>,
    #[serde(default)]
    pub burst_data: Option<BurstData>,
    #[serde(default = "default_crawl_recoil")]
    pub crawl_recoil_multiplier: f32,
    #[serde(default)]
    pub recoil: Option<GunRecoil>,
    #[serde(default)]
    pub recoil_push: Option<GunRecoilPushData>,
    #[serde(default = "default_hurt_bob")]
    pub hurt_bob_tweak_multiplier: f32,
    /// `GunData.java:52-53`: force exiting ADS when starting reload (default `false`).
    #[serde(default)]
    pub force_aim_exit_on_reload: bool,
    /// `GunData.java:54-55`: force exiting ADS when cycling manual bolt (default `false`).
    #[serde(default)]
    pub force_aim_exit_on_bolt: bool,
    #[serde(default)]
    pub inaccuracy: HashMap<String, f32>,
    #[serde(default)]
    pub melee: Option<GunMeleeData>,
    #[serde(default)]
    pub heat: Option<GunHeatData>,
    #[serde(default)]
    pub allow_attachment_types: Vec<AttachmentType>,
    #[serde(default)]
    pub builtin_attachments: HashMap<AttachmentType, BuiltinAttachmentEntry>,
    /// Per-gun attachment stat overrides (TaCZ 1.2.0 `exclusive_attachments`).
    #[serde(default)]
    pub exclusive_attachments: HashMap<ResourceId, super::item_data::AttachmentData>,
}

/// Entry in `builtin_attachments`: either a single default attachment ID (legacy)
/// or a TaCZ 1.2.0 virtual OEM attachment group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BuiltinAttachmentEntry {
    Single(ResourceId),
    Group {
        #[serde(default)]
        attachments: Vec<ResourceId>,
        #[serde(default)]
        default_attached: Option<ResourceId>,
        #[serde(default)]
        display_attachment: Option<ResourceId>,
        #[serde(default)]
        show_icon: Option<bool>,
    },
}

impl BuiltinAttachmentEntry {
    /// Returns the attachment ID mounted by default on a newly created gun, if any.
    pub fn default_attachment_id(&self) -> Option<&ResourceId> {
        match self {
            Self::Single(id) => Some(id),
            Self::Group {
                default_attached,
                display_attachment,
                ..
            } => default_attached.as_ref().or(display_attachment.as_ref()),
        }
    }

    /// Returns all unique built-in attachment IDs in deterministic display order.
    pub fn all_ids(&self) -> Vec<&ResourceId> {
        let mut out = Vec::new();
        match self {
            Self::Single(id) => out.push(id),
            Self::Group {
                attachments,
                default_attached,
                display_attachment,
                ..
            } => {
                if let Some(d) = default_attached && !out.contains(&d) {
                    out.push(d);
                }
                if let Some(d) = display_attachment && !out.contains(&d) {
                    out.push(d);
                }
                for id in attachments {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
        }
        out
    }

    /// Returns `true` if `id` belongs to this built-in attachment entry.
    pub fn contains(&self, id: &ResourceId) -> bool {
        match self {
            Self::Single(single) => single == id,
            Self::Group {
                attachments,
                default_attached,
                display_attachment,
                ..
            } => {
                attachments.iter().any(|a| a == id)
                    || default_attached.as_ref() == Some(id)
                    || display_attachment.as_ref() == Some(id)
            }
        }
    }
}

/// Trigger-charge mode matching TaCZ 1.2.0 `ChargingData.type`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargingMode {
    #[default]
    Auto,
    Hold,
    Delay,
}

/// Per-fire-mode delayed-trigger / hammer-charge configuration (`taurus500`, `rhino357`, `taurus943`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChargingData {
    #[serde(rename = "type", default)]
    pub mode: ChargingMode,
    #[serde(default = "default_charge_inc")]
    pub increase_per_tick: f32,
    #[serde(default = "default_charge_dec")]
    pub decrease_per_tick: f32,
    #[serde(default)]
    pub decrease_on_fire: f32,
    #[serde(default = "default_one_f32")]
    pub max_charge: f32,
    #[serde(default = "default_charge_threshold")]
    pub fire_threshold: f32,
    #[serde(default = "default_true")]
    pub charge_during_cooldown: bool,
}

impl Default for ChargingData {
    fn default() -> Self {
        Self {
            mode: ChargingMode::Auto,
            increase_per_tick: default_charge_inc(),
            decrease_per_tick: default_charge_dec(),
            decrease_on_fire: 0.0,
            max_charge: 1.0,
            fire_threshold: default_charge_threshold(),
            charge_during_cooldown: true,
        }
    }
}

impl GunData {
    /// Returns the active charging configuration for `mode`, if any.
    #[inline]
    pub fn charging_for(&self, mode: FireMode) -> Option<&ChargingData> {
        self.charging.as_ref()?.get(&mode)
    }
}

/// Bolt action mechanism of a firearm (`GunData.java:36` defaults to `OPEN_BOLT`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoltType {
    #[default]
    OpenBolt,
    ClosedBolt,
    ManualAction,
}

/// Selectable firing mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireMode {
    Unknown,
    Auto,
    Semi,
    Burst,
}

/// Per-fire-mode stat overrides (`fire_mode_adjust`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FireModeAdjustData {
    #[serde(default)]
    pub damage: f32,
    #[serde(default)]
    pub rpm: i32,
    #[serde(default)]
    pub speed: f32,
    #[serde(default)]
    pub knockback: f32,
    #[serde(default)]
    pub armor_ignore: f32,
    #[serde(default)]
    pub head_shot_multiplier: f32,
    #[serde(default)]
    pub aim_inaccuracy: f32,
    #[serde(default)]
    pub other_inaccuracy: f32,
}

/// Ballistic parameters of the projectile fired by a gun.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BulletData {
    #[serde(default = "default_one_f32")]
    pub life: f32,
    #[serde(default = "default_one_u32")]
    pub bullet_amount: u32,
    pub damage: f32,
    #[serde(default = "default_tracer_interval")]
    pub tracer_count_interval: i32,
    #[serde(default)]
    pub extra_damage: Option<ExtraDamageData>,
    pub speed: f32,
    #[serde(default)]
    pub gravity: f32,
    #[serde(default)]
    pub knockback: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default = "default_one_u32")]
    pub pierce: u32,
    #[serde(default)]
    pub ignite: Option<IgniteData>,
    /// `BulletData.java:28-29`: burn duration in ticks applied on entity hit (default `2`).
    #[serde(default = "default_ignite_entity_time")]
    pub ignite_entity_time: u32,
    #[serde(default)]
    pub explosion: Option<ExplosionData>,
}

/// Armor penetration, headshot multiplier, and stepped distance damage table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtraDamageData {
    #[serde(default)]
    pub armor_ignore: f32,
    #[serde(default = "default_one_f32")]
    pub head_shot_multiplier: f32,
    #[serde(default)]
    pub damage_adjust: Vec<DistanceDamagePair>,
}

/// Distance threshold in `damage_adjust` (`f32` meters or `"infinite"`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DistanceBound {
    Finite(f32),
    Infinite,
}

impl DistanceBound {
    /// Returns the numeric distance, mapping `Infinite` to `f32::INFINITY`.
    #[inline]
    pub fn as_f32(self) -> f32 {
        match self {
            Self::Finite(d) => d,
            Self::Infinite => f32::INFINITY,
        }
    }
}

impl Serialize for DistanceBound {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Finite(v) => serializer.serialize_f32(*v),
            Self::Infinite => serializer.serialize_str("infinite"),
        }
    }
}

impl<'de> Deserialize<'de> for DistanceBound {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BoundVisitor;
        impl<'de> de::Visitor<'de> for BoundVisitor {
            type Value = DistanceBound;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a finite distance number or the string \"infinite\"")
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Ok(DistanceBound::Finite(v as f32))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(DistanceBound::Finite(v as f32))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(DistanceBound::Finite(v as f32))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.eq_ignore_ascii_case("infinite") {
                    Ok(DistanceBound::Infinite)
                } else {
                    Err(E::custom(format!("invalid distance bound '{v}'")))
                }
            }
        }
        deserializer.deserialize_any(BoundVisitor)
    }
}

/// Single step in `extra_damage.damage_adjust`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DistanceDamagePair {
    pub distance: DistanceBound,
    pub damage: f32,
}

/// Ignition flags for incendiary projectiles or attachments.
///
/// Accepts either a boolean shorthand (`false` / `true`) or `{ ignite_entity, ignite_block }`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct IgniteData {
    pub ignite_entity: bool,
    pub ignite_block: bool,
}

#[derive(Deserialize)]
struct IgniteDataObject {
    #[serde(default)]
    ignite_entity: bool,
    #[serde(default)]
    ignite_block: bool,
}

impl<'de> Deserialize<'de> for IgniteData {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value {
            serde_json::Value::Bool(b) => Ok(Self {
                ignite_entity: b,
                ignite_block: b,
            }),
            serde_json::Value::Object(_) => {
                let obj: IgniteDataObject =
                    serde_json::from_value(value).map_err(de::Error::custom)?;
                Ok(Self {
                    ignite_entity: obj.ignite_entity,
                    ignite_block: obj.ignite_block,
                })
            }
            other => Err(de::Error::custom(format!(
                "expected bool or object for ignite, got {other}"
            ))),
        }
    }
}

/// Explosive payload configuration for rockets / explosive rounds.
///
/// Accepts either a boolean shorthand (`false` / `true`) or the full explosion object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ExplosionData {
    pub explode: bool,
    pub damage: f32,
    pub radius: f32,
    pub knockback: bool,
    pub destroy_block: bool,
    pub delay: f32,
}

#[derive(Deserialize)]
struct ExplosionDataObject {
    #[serde(default)]
    explode: bool,
    #[serde(default)]
    damage: f32,
    #[serde(default)]
    radius: f32,
    #[serde(default)]
    knockback: bool,
    #[serde(default)]
    destroy_block: bool,
    #[serde(default)]
    delay: f32,
}

impl<'de> Deserialize<'de> for ExplosionData {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value {
            serde_json::Value::Bool(b) => Ok(Self {
                explode: b,
                ..Self::default()
            }),
            serde_json::Value::Object(_) => {
                let obj: ExplosionDataObject =
                    serde_json::from_value(value).map_err(de::Error::custom)?;
                Ok(Self {
                    explode: obj.explode,
                    damage: obj.damage,
                    radius: obj.radius,
                    knockback: obj.knockback,
                    destroy_block: obj.destroy_block,
                    delay: obj.delay,
                })
            }
            other => Err(de::Error::custom(format!(
                "expected bool or object for explosion, got {other}"
            ))),
        }
    }
}

/// Firing audio attenuation multipliers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireSoundData {
    #[serde(default = "default_one_f32")]
    pub fire_multiplier: f32,
    #[serde(default = "default_one_f32")]
    pub silence_multiplier: f32,
}

impl Default for FireSoundData {
    fn default() -> Self {
        Self {
            fire_multiplier: 1.0,
            silence_multiplier: 1.0,
        }
    }
}

/// Reloading mechanism type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadType {
    #[default]
    Magazine,
    Fuel,
    Inventory,
}

/// Reload timing configuration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReloadData {
    #[serde(rename = "type", default)]
    pub reload_type: ReloadType,
    #[serde(default)]
    pub feed: Option<ReloadTimings>,
    #[serde(default)]
    pub cooldown: Option<ReloadTimings>,
    #[serde(default)]
    pub infinite: bool,
}

impl ReloadData {
    /// The gun has no magazine of its own (minigun): every shot takes a round from the inventory.
    pub fn fed_from_inventory(&self) -> bool {
        self.reload_type == ReloadType::Inventory
    }
}

/// Empty and tactical reload durations in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReloadTimings {
    #[serde(default)]
    pub empty: f32,
    #[serde(default)]
    pub tactical: f32,
}

/// Movement speed modifiers while holding, aiming, or reloading the gun.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MovementSpeedData {
    #[serde(default)]
    pub base: f32,
    #[serde(default)]
    pub aim: f32,
    #[serde(default)]
    pub reload: f32,
}

/// Burst firing parameters (`BurstData.java:5-14`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurstData {
    #[serde(default)]
    pub continuous_shoot: bool,
    #[serde(default = "default_burst_count")]
    pub count: u32,
    #[serde(default = "default_burst_bpm")]
    pub bpm: u32,
    #[serde(default = "default_one_f32")]
    pub min_interval: f32,
}

impl Default for BurstData {
    fn default() -> Self {
        Self {
            continuous_shoot: false,
            count: default_burst_count(),
            bpm: default_burst_bpm(),
            min_interval: 1.0,
        }
    }
}

/// Pitch and yaw recoil spline keyframes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GunRecoil {
    #[serde(default)]
    pub pitch: Vec<RecoilKeyFrame>,
    #[serde(default)]
    pub yaw: Vec<RecoilKeyFrame>,
}

/// Knockback push applied to the shooter per shot (TaCZ 1.2.0 `GunRecoilPushData`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GunRecoilPushData {
    #[serde(default)]
    pub ground_strength: f64,
    #[serde(default)]
    pub air_strength: f64,
    #[serde(default)]
    pub sneak_strength: Option<f64>,
    #[serde(default)]
    pub crawl_strength: Option<f64>,
    #[serde(default)]
    pub per_projectile: bool,
    #[serde(default)]
    pub projectile_multiplier: f64,
}

/// Single keyframe in a recoil curve (`time` in seconds, `[min, max]` angle range).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecoilKeyFrame {
    pub time: f32,
    pub value: [f32; 2],
}

/// Gun melee attack configuration (`GunMeleeData.java:6-13`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunMeleeData {
    #[serde(default = "default_one_f32")]
    pub distance: f32,
    #[serde(default = "default_one_f32")]
    pub cooldown: f32,
    #[serde(default)]
    pub default: Option<MeleeAttackData>,
}

impl Default for GunMeleeData {
    fn default() -> Self {
        Self {
            distance: 1.0,
            cooldown: 1.0,
            default: None,
        }
    }
}

/// Default stock/bayonet melee strike stats (`GunDefaultMeleeData.java:5-20`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeleeAttackData {
    #[serde(default = "default_melee_anim")]
    pub animation_type: String,
    #[serde(default = "default_one_f32")]
    pub distance: f32,
    #[serde(default = "default_melee_range_angle")]
    pub range_angle: f32,
    #[serde(default)]
    pub cooldown: f32,
    #[serde(default)]
    pub damage: f32,
    #[serde(default = "default_melee_knockback")]
    pub knockback: f32,
    #[serde(default = "default_melee_prep")]
    pub prep: f32,
}

impl Default for MeleeAttackData {
    fn default() -> Self {
        Self {
            animation_type: default_melee_anim(),
            distance: 1.0,
            range_angle: default_melee_range_angle(),
            cooldown: 0.0,
            damage: 0.0,
            knockback: default_melee_knockback(),
            prep: default_melee_prep(),
        }
    }
}

/// Thermal / overheat parameters for heat-managed weapons (`GunHeatData.java:5-25`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunHeatData {
    #[serde(default = "default_heat_max")]
    pub max: f32,
    #[serde(default = "default_heat_per_shot")]
    pub per_shot: f32,
    #[serde(default = "default_one_f32")]
    pub cooling_multiplier: f32,
    #[serde(default = "default_cooling_delay")]
    pub cooling_delay: u64,
    #[serde(default = "default_over_heat_time")]
    pub over_heat_time: u64,
    #[serde(default)]
    pub inventory_cooling_per_tick: f32,
    #[serde(default = "default_one_f32")]
    pub min_inaccuracy: f32,
    #[serde(default = "default_one_f32")]
    pub max_inaccuracy: f32,
    #[serde(default = "default_one_f32")]
    pub min_rpm_mod: f32,
    #[serde(default = "default_one_f32")]
    pub max_rpm_mod: f32,
}

impl Default for GunHeatData {
    fn default() -> Self {
        Self {
            max: default_heat_max(),
            per_shot: default_heat_per_shot(),
            cooling_multiplier: 1.0,
            cooling_delay: default_cooling_delay(),
            over_heat_time: default_over_heat_time(),
            inventory_cooling_per_tick: 0.0,
            min_inaccuracy: 1.0,
            max_inaccuracy: 1.0,
            min_rpm_mod: 1.0,
            max_rpm_mod: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn deserializes_reference_ak47_index_and_data() {
        let index_jsonc = r#"
        // Reference index/guns/ak47.json
        {
            "name": "tacz.gun.ak47.name",
            "display": "tacz:ak47_display",
            "data": "tacz:ak47_data",
            "tooltip": "tacz.gun.ak47.desc",
            "type": "rifle",
            "sort": 1,
        }
        "#;
        let idx: GunIndex = from_jsonc_str(index_jsonc).unwrap();
        assert_eq!(idx.name, "tacz.gun.ak47.name");
        assert_eq!(idx.display.to_string(), "tacz:ak47_display");
        assert_eq!(idx.data.to_string(), "tacz:ak47_data");
        assert_eq!(idx.gun_type, "rifle");
        assert_eq!(idx.item_type, "modern_kinetic");

        let data_jsonc = r#"
        {
            "ammo": "tacz:762x39",
            "ammo_amount": 30,
            "extended_mag_ammo_amount": [35, 40, 45],
            "bolt": "closed_bolt",
            "rpm": 600,
            "bullet": {
                "life": 0.8,
                "bullet_amount": 1,
                "damage": 9.5,
                "tracer_count_interval": 0,
                "extra_damage": {
                    "armor_ignore": 0.25,
                    "head_shot_multiplier": 2.0,
                    "damage_adjust": [
                        {"distance": 25, "damage": 9.5},
                        {"distance": 55, "damage": 8.0},
                        {"distance": "infinite", "damage": 6.5}
                    ]
                },
                "speed": 260,
                "gravity": 0.0245,
                "knockback": 0,
                "friction": 0.01,
                "pierce": 2
            },
            "reload": {
                "type": "magazine",
                "feed": { "empty": 2.25, "tactical": 1.55 },
                "cooldown": { "empty": 2.85, "tactical": 2.15 }
            },
            "draw_time": 0.5,
            "put_away_time": 0.4,
            "aim_time": 0.22,
            "sprint_time": 0.2,
            "weight": 4.3,
            "fire_mode": ["auto", "semi"],
            "recoil": {
                "pitch": [
                    {"time": 0, "value": [0.7, 0.7]},
                    {"time": 0.3, "value": [0.7, 0.7]},
                    {"time": 0.55, "value": [-0.15, -0.15]},
                    {"time": 0.7, "value": [0, 0]}
                ],
                "yaw": [
                    {"time": 0, "value": [-0.35, 0.35]},
                    {"time": 0.3, "value": [-0.35, 0.35]},
                    {"time": 0.55, "value": [0, 0]}
                ]
            },
            "inaccuracy": {
                "stand": 5.0,
                "move": 6.5,
                "sneak": 3.5,
                "lie": 2.5,
                "aim": 0.15
            },
            "allow_attachment_types": ["scope", "muzzle", "extended_mag", "stock", "grip"],
        }
        "#;
        let gun: GunData = from_jsonc_str(data_jsonc).unwrap();
        assert_eq!(gun.ammo.to_string(), "tacz:762x39");
        assert_eq!(gun.ammo_amount, 30);
        assert_eq!(gun.extended_mag_ammo_amount, Some(vec![35, 40, 45]));
        assert_eq!(gun.bolt, BoltType::ClosedBolt);
        assert_eq!(gun.rpm, 600);
        assert_eq!(gun.fire_mode, vec![FireMode::Auto, FireMode::Semi]);
        let extra = gun.bullet.extra_damage.as_ref().unwrap();
        assert_eq!(extra.damage_adjust.len(), 3);
        assert_eq!(extra.damage_adjust[2].distance, DistanceBound::Infinite);
        assert_eq!(extra.damage_adjust[2].damage, 6.5);
        assert_eq!(gun.allow_attachment_types.len(), 5);
    }

    #[test]
    fn serde_defaults_match_tacz_java() {
        let minimal: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:9mm",
                "bullet": { "damage": 5.0, "speed": 150.0 },
                "burst_data": {},
                "melee": { "default": {} },
                "heat": {},
                "charging": { "semi": {} }
            }"#,
        )
        .unwrap();
        assert_eq!(minimal.ammo_amount, 30);
        assert_eq!(minimal.bolt, BoltType::OpenBolt);
        assert_eq!(minimal.rpm, 300);
        assert!((minimal.draw_time - 0.4).abs() < 1e-6);
        assert!((minimal.put_away_time - 0.4).abs() < 1e-6);
        assert!((minimal.aim_time - 0.2).abs() < 1e-6);
        assert!((minimal.sprint_time - 0.2).abs() < 1e-6);
        assert!((minimal.bolt_action_time - 0.0).abs() < 1e-6);
        assert!((minimal.bolt_feed_time - (-1.0)).abs() < 1e-6);
        assert!((minimal.crawl_recoil_multiplier - 0.5).abs() < 1e-6);
        assert!((minimal.hurt_bob_tweak_multiplier - 0.05).abs() < 1e-6);
        let b = minimal.burst_data.unwrap();
        assert_eq!((b.count, b.bpm), (3, 200));
        assert!((b.min_interval - 1.0).abs() < 1e-6);
        let c = minimal.charging.unwrap()[&FireMode::Semi];
        assert!((c.increase_per_tick - 0.2).abs() < 1e-6);
        assert!((c.decrease_per_tick - 0.5).abs() < 1e-6);
        assert!((c.max_charge - 1.0).abs() < 1e-6);
        assert!((c.fire_threshold - 0.6).abs() < 1e-6);
        assert!(c.charge_during_cooldown);
        let m = minimal.melee.unwrap();
        assert!((m.distance - 1.0).abs() < 1e-6);
        assert!((m.cooldown - 1.0).abs() < 1e-6);
        let md = m.default.unwrap();
        assert_eq!(md.animation_type, "melee_push");
        assert!((md.distance - 1.0).abs() < 1e-6);
        assert!((md.range_angle - 30.0).abs() < 1e-6);
        assert!((md.knockback - 0.2).abs() < 1e-6);
        assert!((md.prep - 0.1).abs() < 1e-6);
        let h = minimal.heat.unwrap();
        assert!((h.max - 100.0).abs() < 1e-6);
        assert!((h.per_shot - 3.0).abs() < 1e-6);
        assert_eq!((h.cooling_delay, h.over_heat_time), (1000, 3000));
    }
}
