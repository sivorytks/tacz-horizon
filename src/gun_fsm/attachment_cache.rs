//! Cached attachment modifier aggregation (`AttachmentCacheProperty`, all 17 TaCZ modifiers).
//!
//! Numeric aggregation follows TaCZ's exact formula:
//! `val = (base + sum(addend)) * max(1.0 + sum(percent), 0.0) * prod(max(multiplier, 0.0))`
//! followed by each attachment's optional inline Lua function `(val, base) -> y`.

use std::collections::BTreeMap;

use crate::gun_fsm::item_state::GunItemState;
use crate::gunpack::GunPackError;
use crate::gunpack::gun_data::{
    DistanceDamagePair, ExplosionData, GunData, GunRecoilPushData, IgniteData,
};
use crate::gunpack::item_data::{AttachmentData, ModifierValue};
use crate::gunpack::lua_sandbox::LuaSandbox;
use crate::gunpack::store::GunPackStore;

/// Display clamp for effective range diagram (`EffectiveRangeModifier.java:78-79`).
pub const MAX_EFFECTIVE_RANGE_DISPLAY: f32 = 1024.0;

/// Aggregated firearm stats with all equipped attachments and fire-mode adjustments applied.
///
/// Covers all 17 TaCZ attachment modifiers:
/// 1. `Ads`, 2. `AmmoSpeed`, 3. `ArmorIgnore`, 4. `Damage`, 5. `EffectiveRange`,
/// 6. `Explosion`, 7. `HeadShot`, 8. `Ignite`, 9. `Inaccuracy`, 10. `Knockback`,
/// 11. `Pierce`, 12. `RecoilPush`, 13. `Recoil`, 14. `Rpm`, 15. `Silence`,
/// 16. `Weight`, 17. `ExtraMovement`.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentCacheProperty {
    /// 1. `Ads`: aim-down-sights transition time in seconds.
    pub ads_time: f32,
    /// 2. `AmmoSpeed`: projectile initial speed.
    pub ammo_speed: f32,
    /// 3. `ArmorIgnore`: armor penetration ratio clamped to `[0.0, 1.0]`.
    pub armor_ignore: f32,
    /// 4. `Damage`: base projectile damage.
    pub damage: f32,
    /// `damage_adjust` pairs with the fire-mode addend and attachment modifiers applied.
    pub damage_adjust: Vec<DistanceDamagePair>,
    /// 5. `EffectiveRange`: first distance threshold of `damage_adjust` in blocks.
    pub effective_range: f32,
    /// 6. `Explosion`: optional explosive payload override.
    pub explosion: Option<ExplosionData>,
    /// 7. `HeadShot`: headshot damage multiplier.
    pub head_shot_multiplier: f32,
    /// 8. `Ignite`: entity/block ignition flags.
    pub ignite: IgniteData,
    /// 9. `Inaccuracy`: per-stance spread (`stand`, `move`, `sneak`, `lie`, `aim`).
    pub inaccuracy: BTreeMap<String, f32>,
    /// 10. `Knockback`: projectile knockback strength.
    pub knockback: f32,
    /// 11. `Pierce`: maximum entity penetration count (`>= 1`).
    pub pierce: u32,
    /// 12. `RecoilPush`: shooter pushback config overridden by attachments (TaCZ 1.2.0 `GunRecoilPushData`).
    pub recoil_push: Option<GunRecoilPushData>,
    /// 13. `Recoil`: pitch and yaw recoil multipliers.
    pub recoil_pitch_multiplier: f32,
    pub recoil_yaw_multiplier: f32,
    /// 14. `Rpm`: effective fire rate in rounds per minute (`>= 1`).
    pub rpm: u32,
    /// 15. `Silence`: hearing distance delta, silenced audio toggle, and silencer presence.
    pub silence_distance_addend: i32,
    pub use_silence_sound: bool,
    pub has_silencer: bool,
    /// 16. `Weight`: total firearm + attachment weight.
    pub weight: f32,
    /// 17. `ExtraMovement`: movement speed modifiers (`base`, `aim`, `reload`).
    pub movement_speed_base: f32,
    pub movement_speed_aim: f32,
    pub movement_speed_reload: f32,
}

/// Evaluates TaCZ's numeric modifier formula over a sequence of [`ModifierValue`] entries:
/// `val = (base + sum(addend)) * max(1.0 + sum(percent), 0.0) * prod(max(multiplier, 0.0))`,
/// then applies any inline Lua `function` hooks `(val, base) -> y` in order.
pub fn aggregate_numeric(
    base: f32,
    modifiers: &[&ModifierValue],
    mut sandbox: Option<&mut LuaSandbox>,
) -> Result<f32, GunPackError> {
    let mut sum_addend = 0.0_f64;
    let mut sum_percent = 0.0_f64;
    let mut prod_mult = 1.0_f64;

    for m in modifiers {
        sum_addend += f64::from(m.addend);
        sum_percent += f64::from(m.percent);
        prod_mult *= f64::from(m.multiplier).max(0.0);
    }

    let mut val = (f64::from(base) + sum_addend) * (1.0 + sum_percent).max(0.0) * prod_mult;

    for m in modifiers {
        if let Some(func) = &m.function
            && let Some(vm) = sandbox.as_deref_mut()
        {
            val = vm.eval_modifier(func, val, f64::from(base))?;
        }
    }

    Ok(val as f32)
}

impl AttachmentCacheProperty {
    /// Recomputes all 17 cached modifiers for `gun_data` + `item_state` using attachment data
    /// from `store` and optional Lua `sandbox` for inline modifier functions.
    pub fn recompute(
        gun_data: &GunData,
        item_state: &GunItemState,
        store: &GunPackStore,
        mut sandbox: Option<&mut LuaSandbox>,
    ) -> Result<Self, GunPackError> {
        // Resolve equipped AttachmentData entries in deterministic slot order.
        // Per-gun `exclusive_attachments` overrides global attachment data (TaCZ 1.2.0).
        let mut equipped: Vec<&AttachmentData> = Vec::new();
        for stack in item_state.attachments.values() {
            if let Some(exclusive) = gun_data.exclusive_attachments.get(&stack.attachment_id) {
                equipped.push(exclusive);
            } else if let Some(att_idx) = store.attachments_index.get(&stack.attachment_id)
                && let Some(att_data) = store.attachments_data.get(&att_idx.data)
            {
                equipped.push(att_data);
            } else if let Some(att_data) = store.attachments_data.get(&stack.attachment_id) {
                equipped.push(att_data);
            }
        }

        let mode_adj = gun_data.fire_mode_adjust.get(&item_state.fire_mode);

        // 1. Ads (supports both `ads` ModifierValue and legacy `ads_addend` shorthand).
        let mut ads_owned: Vec<ModifierValue> = Vec::new();
        for a in &equipped {
            if let Some(m) = &a.ads {
                ads_owned.push(m.clone());
            } else if let Some(addend) = a.ads_addend {
                ads_owned.push(ModifierValue {
                    addend,
                    ..ModifierValue::default()
                });
            }
        }
        let ads_refs: Vec<&ModifierValue> = ads_owned.iter().collect();
        let ads_time = aggregate_numeric(gun_data.aim_time, &ads_refs, sandbox.as_deref_mut())?
            .max(0.0);

        // 2. AmmoSpeed
        let base_speed = gun_data.bullet.speed + mode_adj.map_or(0.0, |a| a.speed);
        let speed_mods: Vec<&ModifierValue> =
            equipped.iter().filter_map(|a| a.ammo_speed.as_ref()).collect();
        let ammo_speed =
            aggregate_numeric(base_speed, &speed_mods, sandbox.as_deref_mut())?.max(1.0);

        // 3. ArmorIgnore
        let base_armor_ignore = gun_data
            .bullet
            .extra_damage
            .as_ref()
            .map_or(0.0, |e| e.armor_ignore)
            + mode_adj.map_or(0.0, |a| a.armor_ignore);
        let ai_mods: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.armor_ignore.as_ref())
            .collect();
        let armor_ignore =
            aggregate_numeric(base_armor_ignore, &ai_mods, sandbox.as_deref_mut())?
                .clamp(0.0, 1.0);

        // 4. Damage
        let base_damage = gun_data.bullet.damage + mode_adj.map_or(0.0, |a| a.damage);
        let dmg_mods: Vec<&ModifierValue> =
            equipped.iter().filter_map(|a| a.damage.as_ref()).collect();
        let damage = aggregate_numeric(base_damage, &dmg_mods, sandbox.as_deref_mut())?.max(0.0);

        // TaCZ `DamageModifier`: every falloff step gets the addend and the modifiers.
        let mut damage_adjust = Vec::new();
        if let Some(extra) = &gun_data.bullet.extra_damage {
            for pair in &extra.damage_adjust {
                let base = pair.damage + mode_adj.map_or(0.0, |a| a.damage);
                damage_adjust.push(DistanceDamagePair {
                    distance: pair.distance,
                    damage: aggregate_numeric(base, &dmg_mods, sandbox.as_deref_mut())?.max(0.0),
                });
            }
        }

        // 5. EffectiveRange
        let base_range = gun_data
            .bullet
            .extra_damage
            .as_ref()
            .and_then(|e| e.damage_adjust.first())
            .map_or(50.0, |p| {
                let d = p.distance.as_f32();
                if d.is_finite() { d } else { 50.0 }
            });
        let range_mods: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.effective_range.as_ref())
            .collect();
        let effective_range =
            aggregate_numeric(base_range, &range_mods, sandbox.as_deref_mut())?.max(0.0);

        // 6. Explosion (`ExplosionModifier.java:35-74`): aggregate flags & numeric values across
        // all attachments instead of replacing only on `explode: true`.
        let base_expl = gun_data.bullet.explosion.unwrap_or(ExplosionData {
            explode: false,
            radius: 0.5,
            damage: 2.0,
            knockback: false,
            destroy_block: false,
            delay: 30.0,
        });
        let mut explode = base_expl.explode;
        let mut knockback_flag = base_expl.knockback;
        let mut destroy_block = base_expl.destroy_block;
        let mut rad_sum = base_expl.radius;
        let mut dmg_sum = base_expl.damage;
        let mut delay_override = base_expl.delay;
        let mut saw_rad = false;
        let mut saw_dmg = false;
        for a in &equipped {
            if let Some(exp) = a.explosion {
                explode |= exp.explode;
                knockback_flag |= exp.knockback;
                destroy_block |= exp.destroy_block;
                if exp.radius != 0.0 {
                    rad_sum += exp.radius;
                    saw_rad = true;
                }
                if exp.damage != 0.0 {
                    dmg_sum += exp.damage;
                    saw_dmg = true;
                }
                if exp.delay != 0.0 {
                    delay_override = exp.delay;
                }
            }
        }
        let explosion = if explode {
            Some(ExplosionData {
                explode: true,
                radius: if saw_rad && !base_expl.explode && base_expl.radius == 0.5 {
                    rad_sum - 0.5
                } else {
                    rad_sum
                },
                damage: if saw_dmg && !base_expl.explode && base_expl.damage == 2.0 {
                    dmg_sum - 2.0
                } else {
                    dmg_sum
                },
                knockback: knockback_flag,
                destroy_block,
                delay: delay_override,
            })
        } else {
            gun_data.bullet.explosion
        };

        // 7. HeadShot
        let base_hs = gun_data
            .bullet
            .extra_damage
            .as_ref()
            .map_or(1.0, |e| e.head_shot_multiplier)
            + mode_adj.map_or(0.0, |a| a.head_shot_multiplier);
        let hs_mods: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.head_shot.as_ref())
            .collect();
        let head_shot_multiplier =
            aggregate_numeric(base_hs, &hs_mods, sandbox.as_deref_mut())?.max(0.0);

        // 8. Ignite (logical OR across gun and attachments).
        let mut ignite = gun_data.bullet.ignite.unwrap_or_default();
        for a in &equipped {
            if let Some(ig) = a.ignite {
                ignite.ignite_entity |= ig.ignite_entity;
                ignite.ignite_block |= ig.ignite_block;
            }
        }

        // 9. Inaccuracy (TaCZ 1.2.0 `InaccuracyModifier`: dedicated modifier per stance group:
        // `aim` -> `aim_inaccuracy`, `sneak` -> `sneak_inaccuracy`, `lie` -> `lie_inaccuracy`,
        // others (`stand`, `move`, ...) -> `inaccuracy` / `inaccuracy_addend`).
        let mut hip_owned: Vec<ModifierValue> = Vec::new();
        for a in &equipped {
            if let Some(m) = &a.inaccuracy {
                hip_owned.push(m.clone());
            } else if let Some(addend) = a.inaccuracy_addend {
                hip_owned.push(ModifierValue {
                    addend,
                    ..ModifierValue::default()
                });
            }
        }
        let hip_refs: Vec<&ModifierValue> = hip_owned.iter().collect();
        let aim_refs: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.aim_inaccuracy.as_ref())
            .collect();
        let sneak_refs: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.sneak_inaccuracy.as_ref())
            .collect();
        let lie_refs: Vec<&ModifierValue> = equipped
            .iter()
            .filter_map(|a| a.lie_inaccuracy.as_ref())
            .collect();

        let mut inaccuracy = BTreeMap::new();
        for (stance, &base_val) in &gun_data.inaccuracy {
            let (adj, mods) = match stance.as_str() {
                "aim" => (mode_adj.map_or(0.0, |a| a.aim_inaccuracy), aim_refs.as_slice()),
                "sneak" => (mode_adj.map_or(0.0, |a| a.other_inaccuracy), sneak_refs.as_slice()),
                "lie" => (mode_adj.map_or(0.0, |a| a.other_inaccuracy), lie_refs.as_slice()),
                _ => (
                    mode_adj.map_or(0.0, |a| a.other_inaccuracy),
                    hip_refs.as_slice(),
                ),
            };
            let v = aggregate_numeric(base_val + adj, mods, sandbox.as_deref_mut())?.max(0.0);
            inaccuracy.insert(stance.clone(), v);
        }

        // 10. Knockback
        let base_kb = gun_data.bullet.knockback + mode_adj.map_or(0.0, |a| a.knockback);
        let kb_mods: Vec<&ModifierValue> =
            equipped.iter().filter_map(|a| a.knockback.as_ref()).collect();
        let knockback = aggregate_numeric(base_kb, &kb_mods, sandbox.as_deref_mut())?.max(0.0);

        // 11. Pierce
        let pierce_mods: Vec<&ModifierValue> =
            equipped.iter().filter_map(|a| a.pierce.as_ref()).collect();
        let pierce = aggregate_numeric(
            gun_data.bullet.pierce as f32,
            &pierce_mods,
            sandbox.as_deref_mut(),
        )?
        .round()
        .max(1.0) as u32;

        // 13. Recoil (`RecoilModifier.java:63-65,119-128`): evaluate against max first-keyframe amplitude.
        let mut pitch_mods: Vec<&ModifierValue> = Vec::new();
        let mut yaw_mods: Vec<&ModifierValue> = Vec::new();
        for a in &equipped {
            if let Some(rec) = a.recoil.as_ref().or(a.recoil_modifier.as_ref()) {
                if let Some(p) = &rec.pitch {
                    pitch_mods.push(p);
                }
                if let Some(y) = &rec.yaw {
                    yaw_mods.push(y);
                }
            }
        }
        let max_frame_amp = |frames: &[crate::gunpack::gun_data::RecoilKeyFrame]| -> f32 {
            frames
                .first()
                .map_or(0.0, |f| f.value[0].abs().max(f.value[1].abs()))
        };
        let (pitch_amp, yaw_amp) = gun_data.recoil.as_ref().map_or((0.0, 0.0), |r| {
            (max_frame_amp(&r.pitch), max_frame_amp(&r.yaw))
        });
        let eval_recoil_mult = |mods: &[&ModifierValue], amp: f32, sb: &mut Option<&mut LuaSandbox>| -> Result<f32, GunPackError> {
            let has_addend = mods.iter().any(|m| m.addend.abs() > 1e-6);
            if has_addend && amp > 1e-6 {
                Ok((aggregate_numeric(amp, mods, sb.as_deref_mut())? / amp).max(0.0))
            } else {
                Ok(aggregate_numeric(1.0, mods, sb.as_deref_mut())?.max(0.0))
            }
        };
        let recoil_pitch_multiplier = eval_recoil_mult(&pitch_mods, pitch_amp, &mut sandbox)?;
        let recoil_yaw_multiplier = eval_recoil_mult(&yaw_mods, yaw_amp, &mut sandbox)?;

        // 14. Rpm (`GunData.java:142`: non-positive base falls back to 300).
        let raw_base_rpm = gun_data.rpm as i32 + mode_adj.map_or(0, |a| a.rpm);
        let base_rpm = if raw_base_rpm <= 0 { 300.0 } else { raw_base_rpm as f32 };
        let rpm_mods: Vec<&ModifierValue> =
            equipped.iter().filter_map(|a| a.rpm.as_ref()).collect();
        let rpm = aggregate_numeric(base_rpm, &rpm_mods, sandbox.as_deref_mut())?
            .round()
            .clamp(1.0, 1200.0) as u32;

        // 15. Silence (`SilenceModifier.java:36-62`: prefer `distance` Modifier over legacy `distance_addend`).
        let mut silence_owned: Vec<ModifierValue> = Vec::new();
        let mut use_silence_sound = false;
        let mut has_silencer = false;
        for a in &equipped {
            if let Some(s) = &a.silence {
                has_silencer = true;
                if let Some(m) = &s.distance {
                    silence_owned.push(m.clone());
                } else if s.distance_addend != 0 {
                    silence_owned.push(ModifierValue {
                        addend: s.distance_addend as f32,
                        ..ModifierValue::default()
                    });
                }
                use_silence_sound |= s.use_silence_sound;
            }
        }
        let silence_refs: Vec<&ModifierValue> = silence_owned.iter().collect();
        let silence_distance_addend = (aggregate_numeric(
            64.0,
            &silence_refs,
            sandbox.as_deref_mut(),
        )?
        .round() as i32)
            - 64;

        // 16. Weight (`WeightModifier`: do not double-count legacy `weight` when `weight_modifier` is present).
        let mut weight_addends: Vec<ModifierValue> = Vec::new();
        let mut weight_mods: Vec<&ModifierValue> = Vec::new();
        for a in &equipped {
            if let Some(w_mod) = &a.weight_modifier {
                weight_mods.push(w_mod);
            } else if a.weight != 0.0 {
                weight_addends.push(ModifierValue {
                    addend: a.weight,
                    percent: 0.0,
                    multiplier: 1.0,
                    function: None,
                });
            }
        }
        for m in &weight_addends {
            weight_mods.push(m);
        }
        let weight = aggregate_numeric(gun_data.weight, &weight_mods, sandbox.as_deref_mut())?
            .max(0.0);

        // 12. RecoilPush (TaCZ 1.2.0 `RecoilPushModifier`: replaces gun's `GunRecoilPushData`).
        let mut recoil_push = gun_data.recoil_push;
        for a in &equipped {
            if let Some(rp) = a.recoil_push {
                recoil_push = Some(rp);
            }
        }

        // 17. ExtraMovement (`MoveSpeed.java:47-49`: sum base + attachments, clamp `>= 0.0`).
        let movement_speed_base = (gun_data.movement_speed.base
            + equipped
                .iter()
                .filter_map(|a| a.movement_speed.as_ref())
                .map(|m| m.base)
                .sum::<f32>())
        .max(0.0);
        let movement_speed_aim = (gun_data.movement_speed.aim
            + equipped
                .iter()
                .filter_map(|a| a.movement_speed.as_ref())
                .map(|m| m.aim)
                .sum::<f32>())
        .max(0.0);
        let movement_speed_reload = (gun_data.movement_speed.reload
            + equipped
                .iter()
                .filter_map(|a| a.movement_speed.as_ref())
                .map(|m| m.reload)
                .sum::<f32>())
        .max(0.0);

        Ok(Self {
            damage_adjust,
            ads_time,
            ammo_speed,
            armor_ignore,
            damage,
            effective_range,
            explosion,
            head_shot_multiplier,
            ignite,
            inaccuracy,
            knockback,
            pierce,
            recoil_push,
            recoil_pitch_multiplier,
            recoil_yaw_multiplier,
            rpm,
            silence_distance_addend,
            use_silence_sound,
            has_silencer,
            weight,
            movement_speed_base,
            movement_speed_aim,
            movement_speed_reload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gun_fsm::item_state::AttachmentStack;
    use crate::gunpack::ResourceId;
    use crate::gunpack::item_data::{AttachmentIndex, AttachmentType, RecoilModifier, SilenceData};
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn numeric_formula_and_lua_inline_modifier() {
        let m1 = ModifierValue {
            addend: 2.0,
            percent: 0.25,
            multiplier: 1.2,
            function: None,
        };
        let m2 = ModifierValue {
            addend: 3.0,
            percent: -0.05,
            multiplier: 0.5,
            function: Some("if (x > 8) then y = 8 else y = x end".into()),
        };

        // Without Lua: (10 + 2 + 3) * (1 + 0.25 - 0.05) * (1.2 * 0.5) = 15 * 1.2 * 0.6 = 10.8
        let raw = aggregate_numeric(10.0, &[&m1, &m2], None).unwrap();
        assert!((raw - 10.8).abs() < 1e-4, "expected 10.8, got {raw}");

        // With Lua inline clamp: 10.8 -> 8.0
        let mut vm = LuaSandbox::new(BTreeMap::new()).unwrap();
        let clamped = aggregate_numeric(10.0, &[&m1, &m2], Some(&mut vm)).unwrap();
        assert!((clamped - 8.0).abs() < 1e-4, "expected 8.0, got {clamped}");

        // Negative percent clamps to 0.0
        let neg = ModifierValue {
            addend: 0.0,
            percent: -2.0,
            multiplier: 1.0,
            function: None,
        };
        assert_eq!(aggregate_numeric(10.0, &[&neg], None).unwrap(), 0.0);
    }

    #[test]
    fn recomputes_all_17_modifiers_across_equipped_attachments() {
        let gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "ammo_amount": 30,
                "rpm": 600,
                "aim_time": 0.20,
                "weight": 4.0,
                "movement_speed": { "base": 0.0, "aim": -0.15, "reload": -0.10 },
                "fire_mode": ["auto", "semi"],
                "bullet": {
                    "damage": 10.0,
                    "speed": 200.0,
                    "knockback": 0.2,
                    "pierce": 1,
                    "extra_damage": {
                        "armor_ignore": 0.2,
                        "head_shot_multiplier": 2.0,
                        "damage_adjust": [
                            { "distance": 30.0, "damage": 10.0 },
                            { "distance": "infinite", "damage": 7.0 }
                        ]
                    }
                },
                "inaccuracy": { "stand": 4.0, "aim": 0.2 }
            }"#,
        )
        .unwrap();

        let mut store = GunPackStore::default();
        let muzzle_id = ResourceId::parse("tacz:muzzle_test").unwrap();
        let muzzle_data_id = ResourceId::parse("tacz:muzzle_test_data").unwrap();
        store.attachments_index.insert(
            muzzle_id.clone(),
            AttachmentIndex {
                name: "test".into(),
                display: ResourceId::parse("tacz:muzzle_test_display").unwrap(),
                data: muzzle_data_id.clone(),
                attachment_type: AttachmentType::Muzzle,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            muzzle_data_id,
            AttachmentData {
                weight: 0.5,
                ads: Some(ModifierValue {
                    addend: 0.05,
                    ..ModifierValue::default()
                }),
                ammo_speed: Some(ModifierValue {
                    percent: 0.1,
                    ..ModifierValue::default()
                }),
                armor_ignore: Some(ModifierValue {
                    addend: 0.15,
                    ..ModifierValue::default()
                }),
                damage: Some(ModifierValue {
                    addend: 2.0,
                    ..ModifierValue::default()
                }),
                effective_range: Some(ModifierValue {
                    addend: 10.0,
                    ..ModifierValue::default()
                }),
                head_shot: Some(ModifierValue {
                    addend: 0.5,
                    ..ModifierValue::default()
                }),
                inaccuracy: Some(ModifierValue {
                    multiplier: 0.8,
                    ..ModifierValue::default()
                }),
                aim_inaccuracy: Some(ModifierValue {
                    multiplier: 0.5,
                    ..ModifierValue::default()
                }),
                knockback: Some(ModifierValue {
                    addend: 0.3,
                    ..ModifierValue::default()
                }),
                pierce: Some(ModifierValue {
                    addend: 2.0,
                    ..ModifierValue::default()
                }),
                recoil: Some(RecoilModifier {
                    pitch: Some(ModifierValue {
                        percent: -0.2,
                        ..ModifierValue::default()
                    }),
                    yaw: Some(ModifierValue {
                        percent: -0.1,
                        ..ModifierValue::default()
                    }),
                }),
                rpm: Some(ModifierValue {
                    addend: 60.0,
                    ..ModifierValue::default()
                }),
                silence: Some(SilenceData {
                    distance_addend: -16,
                    distance: None,
                    use_silence_sound: true,
                }),
                ignite: Some(IgniteData {
                    ignite_entity: true,
                    ignite_block: false,
                }),
                explosion: Some(ExplosionData {
                    explode: true,
                    damage: 15.0,
                    radius: 3.0,
                    knockback: true,
                    destroy_block: false,
                    delay: 0.0,
                }),
                ..AttachmentData::default()
            },
        );

        let mut state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun_data);
        state.install_attachment(AttachmentType::Muzzle, AttachmentStack::new(muzzle_id));

        let mut vm = LuaSandbox::new(BTreeMap::new()).unwrap();
        let cache =
            AttachmentCacheProperty::recompute(&gun_data, &state, &store, Some(&mut vm)).unwrap();

        assert!((cache.ads_time - 0.25).abs() < 1e-5);
        assert!((cache.ammo_speed - 220.0).abs() < 1e-4);
        assert!((cache.armor_ignore - 0.35).abs() < 1e-5);
        assert!((cache.damage - 12.0).abs() < 1e-5);
        assert!((cache.effective_range - 40.0).abs() < 1e-5);
        assert!(cache.explosion.unwrap().explode);
        assert!((cache.head_shot_multiplier - 2.5).abs() < 1e-5);
        assert!(cache.ignite.ignite_entity);
        assert!((cache.inaccuracy["stand"] - 3.2).abs() < 1e-5);
        assert!((cache.inaccuracy["aim"] - 0.1).abs() < 1e-5);
        assert!((cache.knockback - 0.5).abs() < 1e-5);
        assert_eq!(cache.pierce, 3);
        assert_eq!(cache.recoil_push, None);
        assert!((cache.recoil_pitch_multiplier - 0.8).abs() < 1e-5);
        assert!((cache.recoil_yaw_multiplier - 0.9).abs() < 1e-5);
        assert_eq!(cache.rpm, 660);
        assert_eq!(cache.silence_distance_addend, -16);
        assert!(cache.use_silence_sound);
        assert!((cache.weight - 4.5).abs() < 1e-5);
        assert!((cache.movement_speed_base - 0.0).abs() < 1e-5);
        // Match `MoveSpeed.java:47-49`: clamped >= 0.0.
        assert!((cache.movement_speed_aim - 0.0).abs() < 1e-5);
        assert!((cache.movement_speed_reload - 0.0).abs() < 1e-5);
    }

    #[test]
    fn weight_modifier_and_attachment_movement_speed_aggregate() {
        let mut gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 200.0 },
                "weight": 4.0,
                "movement_speed": { "base": 0.0, "aim": -0.20, "reload": -0.10 }
            }"#,
        )
        .unwrap();
        gun_data.allow_attachment_types = vec![AttachmentType::Stock];

        let mut store = GunPackStore::default();
        let stock_id = ResourceId::parse("tacz:light_stock").unwrap();
        let stock_data_id = ResourceId::parse("tacz:light_stock_data").unwrap();
        store.attachments_index.insert(
            stock_id.clone(),
            AttachmentIndex {
                name: "Light Stock".into(),
                display: stock_id.clone(),
                data: stock_data_id.clone(),
                attachment_type: AttachmentType::Stock,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            stock_data_id,
            AttachmentData {
                weight: 0.2,
                weight_modifier: Some(ModifierValue {
                    percent: -0.25,
                    ..ModifierValue::default()
                }),
                movement_speed: Some(crate::gunpack::gun_data::MovementSpeedData {
                    base: 0.05,
                    aim: 0.10,
                    reload: -0.05,
                }),
                ..AttachmentData::default()
            },
        );

        let mut state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun_data);
        state.install_attachment(AttachmentType::Stock, AttachmentStack::new(stock_id));

        let cache = AttachmentCacheProperty::recompute(&gun_data, &state, &store, None).unwrap();
        // `weight_modifier` supersedes legacy `weight: 0.2`: 4.0 * (1 - 0.25) = 3.0.
        assert!((cache.weight - 3.0).abs() < 1e-5, "weight={}", cache.weight);
        assert!((cache.movement_speed_base - 0.05).abs() < 1e-5);
        assert!((cache.movement_speed_aim - 0.0).abs() < 1e-5);
        assert!((cache.movement_speed_reload - 0.0).abs() < 1e-5);
    }

    #[test]
    fn inaccuracy_stances_use_dedicated_modifiers() {
        let mut gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:556x45",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 200.0 },
                "inaccuracy": {
                    "stand": 4.0,
                    "move": 5.0,
                    "sneak": 2.0,
                    "lie": 1.0,
                    "aim": 0.4
                }
            }"#,
        )
        .unwrap();
        gun_data.allow_attachment_types = vec![AttachmentType::Laser, AttachmentType::Grip];

        let mut store = GunPackStore::default();
        // Matches `laser_peq6_data.json` from tacz_default_gun.
        let laser_id = ResourceId::parse("tacz:laser_peq6").unwrap();
        let laser_data_id = ResourceId::parse("tacz:laser_peq6_data").unwrap();
        store.attachments_index.insert(
            laser_id.clone(),
            AttachmentIndex {
                name: "PEQ-6".into(),
                display: laser_id.clone(),
                data: laser_data_id.clone(),
                attachment_type: AttachmentType::Laser,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            laser_data_id,
            AttachmentData {
                inaccuracy: Some(ModifierValue { multiplier: 0.5, ..ModifierValue::default() }),
                aim_inaccuracy: Some(ModifierValue { multiplier: 0.5, ..ModifierValue::default() }),
                sneak_inaccuracy: Some(ModifierValue { multiplier: 0.35, ..ModifierValue::default() }),
                lie_inaccuracy: Some(ModifierValue { multiplier: 0.75, ..ModifierValue::default() }),
                ..AttachmentData::default()
            },
        );

        let mut state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun_data);
        state.install_attachment(AttachmentType::Laser, AttachmentStack::new(laser_id));

        let cache = AttachmentCacheProperty::recompute(&gun_data, &state, &store, None).unwrap();
        assert!((cache.inaccuracy["stand"] - 2.0).abs() < 1e-5);
        assert!((cache.inaccuracy["move"] - 2.5).abs() < 1e-5);
        assert!((cache.inaccuracy["sneak"] - 0.7).abs() < 1e-5);
        assert!((cache.inaccuracy["lie"] - 0.75).abs() < 1e-5);
        assert!((cache.inaccuracy["aim"] - 0.2).abs() < 1e-5);

        // Matches `grip_troy_data.json`: modifies `inaccuracy` + `sneak_inaccuracy` only, leaving `lie`/`aim` untouched.
        let grip_id = ResourceId::parse("tacz:grip_troy").unwrap();
        let grip_data_id = ResourceId::parse("tacz:grip_troy_data").unwrap();
        store.attachments_index.insert(
            grip_id.clone(),
            AttachmentIndex {
                name: "Troy Grip".into(),
                display: grip_id.clone(),
                data: grip_data_id.clone(),
                attachment_type: AttachmentType::Grip,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            grip_data_id,
            AttachmentData {
                inaccuracy: Some(ModifierValue { multiplier: 0.5, ..ModifierValue::default() }),
                sneak_inaccuracy: Some(ModifierValue { multiplier: 0.5, ..ModifierValue::default() }),
                ..AttachmentData::default()
            },
        );
        let mut grip_state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun_data);
        grip_state.install_attachment(AttachmentType::Grip, AttachmentStack::new(grip_id));

        let grip_cache =
            AttachmentCacheProperty::recompute(&gun_data, &grip_state, &store, None).unwrap();
        assert!((grip_cache.inaccuracy["stand"] - 2.0).abs() < 1e-5);
        assert!((grip_cache.inaccuracy["move"] - 2.5).abs() < 1e-5);
        assert!((grip_cache.inaccuracy["sneak"] - 1.0).abs() < 1e-5);
        assert!((grip_cache.inaccuracy["lie"] - 1.0).abs() < 1e-5);
        assert!((grip_cache.inaccuracy["aim"] - 0.4).abs() < 1e-5);
    }

    #[test]
    fn recoil_push_modifier_overrides_gun_data_not_weight() {
        let mut gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:12g",
                "rpm": 120,
                "bullet": { "damage": 8.0, "speed": 150.0 },
                "weight": 4.0,
                "recoil_push": {
                    "ground_strength": 0.01,
                    "air_strength": 0.05
                }
            }"#,
        )
        .unwrap();
        gun_data.allow_attachment_types = vec![AttachmentType::ExtendedMag];

        let mut store = GunPackStore::default();
        let ammo_mod_id = ResourceId::parse("tacz:ammo_mod_overpressure_recoil").unwrap();
        let ammo_mod_data_id = ResourceId::parse("tacz:ammo_mod_overpressure_recoil_data").unwrap();
        store.attachments_index.insert(
            ammo_mod_id.clone(),
            AttachmentIndex {
                name: "Overpressure".into(),
                display: ammo_mod_id.clone(),
                data: ammo_mod_data_id.clone(),
                attachment_type: AttachmentType::ExtendedMag,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        // Matches `ammo_mod_overpressure_recoil_data.json` from tacz_default_gun.
        let expected = GunRecoilPushData {
            ground_strength: 0.02,
            air_strength: 0.1,
            sneak_strength: Some(0.02),
            crawl_strength: Some(0.02),
            per_projectile: true,
            projectile_multiplier: 0.35,
        };
        store.attachments_data.insert(
            ammo_mod_data_id,
            AttachmentData {
                recoil_push: Some(expected),
                ..AttachmentData::default()
            },
        );

        let mut state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:db_short").unwrap(), &gun_data);
        let base_cache = AttachmentCacheProperty::recompute(&gun_data, &state, &store, None).unwrap();
        assert_eq!(base_cache.recoil_push.unwrap().air_strength, 0.05);

        state.install_attachment(AttachmentType::ExtendedMag, AttachmentStack::new(ammo_mod_id));
        let cache = AttachmentCacheProperty::recompute(&gun_data, &state, &store, None).unwrap();
        assert_eq!(cache.recoil_push, Some(expected));
    }

    #[test]
    fn recoil_amplitude_explosion_aggregation_and_silence_modifier() {
        let mut gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:556x45",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 250.0 },
                "recoil": {
                    "pitch": [{ "time": 0.0, "value": [2.0, 4.0] }],
                    "yaw": [{ "time": 0.0, "value": [-1.0, 1.0] }]
                }
            }"#,
        )
        .unwrap();
        gun_data.allow_attachment_types = vec![AttachmentType::Muzzle, AttachmentType::Grip];

        let mut store = GunPackStore::default();
        let m_id = ResourceId::parse("tacz:sil_expl").unwrap();
        let m_data = ResourceId::parse("tacz:sil_expl_data").unwrap();
        store.attachments_index.insert(
            m_id.clone(),
            AttachmentIndex {
                name: "M".into(),
                display: m_id.clone(),
                data: m_data.clone(),
                attachment_type: AttachmentType::Muzzle,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            m_data,
            AttachmentData {
                recoil: Some(crate::gunpack::item_data::RecoilModifier {
                    pitch: Some(ModifierValue { addend: -1.0, ..ModifierValue::default() }),
                    yaw: None,
                }),
                silence: Some(crate::gunpack::item_data::SilenceData {
                    distance_addend: 0,
                    distance: Some(ModifierValue { percent: -0.5, ..ModifierValue::default() }),
                    use_silence_sound: true,
                }),
                explosion: Some(ExplosionData {
                    explode: true,
                    radius: 1.5,
                    damage: 10.0,
                    knockback: false,
                    destroy_block: false,
                    delay: 5.0,
                }),
                ..AttachmentData::default()
            },
        );

        let g_id = ResourceId::parse("tacz:expl_boost").unwrap();
        let g_data = ResourceId::parse("tacz:expl_boost_data").unwrap();
        store.attachments_index.insert(
            g_id.clone(),
            AttachmentIndex {
                name: "G".into(),
                display: g_id.clone(),
                data: g_data.clone(),
                attachment_type: AttachmentType::Grip,
                tooltip: None,
                sort: 0,
                hidden: false,
            },
        );
        store.attachments_data.insert(
            g_data,
            AttachmentData {
                explosion: Some(ExplosionData {
                    explode: false,
                    radius: 0.5,
                    damage: 5.0,
                    knockback: true,
                    destroy_block: true,
                    delay: 0.0,
                }),
                ..AttachmentData::default()
            },
        );

        let mut state = GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun_data);
        state.install_attachment(AttachmentType::Muzzle, AttachmentStack::new(m_id));
        state.install_attachment(AttachmentType::Grip, AttachmentStack::new(g_id));

        let cache = AttachmentCacheProperty::recompute(&gun_data, &state, &store, None).unwrap();
        // Pitch first frame max amplitude = 4.0; addend -1.0 -> 3.0 / 4.0 = 0.75.
        assert!((cache.recoil_pitch_multiplier - 0.75).abs() < 1e-5, "{}", cache.recoil_pitch_multiplier);
        // Silence percent -0.5 against 64 -> 32 -> addend -32.
        assert_eq!(cache.silence_distance_addend, -32);
        assert!(cache.use_silence_sound);
        // Explosion aggregated from both muzzle (explode=true) and grip (explode=false boost).
        let ex = cache.explosion.expect("explosion enabled");
        assert!(ex.explode && ex.knockback && ex.destroy_block);
        assert!((ex.radius - 2.0).abs() < 1e-5);
        assert!((ex.damage - 15.0).abs() < 1e-5);
        assert!((ex.delay - 5.0).abs() < 1e-5);
    }
}
