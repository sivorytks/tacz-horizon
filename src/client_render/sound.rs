//! Gunpack sound manager (`SoundPlayManager`): silencer attenuation, 3D positional playback,
//! concurrency cap (`MAX_CONCURRENT_SOUNDS`), interruptible sound tracking, and gunpack `.ogg`
//! PCM playback via Horizon SDK `ClientHost::play_local_pcm`.

use mod_api::{ClientHost, SoundPlay, SoundRef, SoundSource, SoundState};

use super::display_data::{ClientAssetStore, GunDisplay};
use crate::gunpack::ResourceId;

/// `SoundPlayManager.DEFAULT_UNLOAD_SOUND` (`SoundPlayManager.java:45`).
pub const DEFAULT_UNLOAD_SOUND: &str = "tacz:attachments/attachment_general_uninstall";

/// `SoundConfig` concurrency defaults referenced by `SoundPlayManager.java`.
pub const MAX_CONCURRENT_SOUNDS: usize = 16;
pub const HIT_SOUND_CONCURRENCY_LIMIT: usize = 1;
pub const DEFAULT_SOUND_CONCURRENCY_LIMIT: usize = 2;
pub const HIGH_FREQ_SOUND_CONCURRENCY_LIMIT: usize = 4;

/// Per-`(entity_id, sound_key)` concurrency bucket (`SoundConfig.java:16-22`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundConcurrencyKind {
    Hit,
    Default,
    HighFrequency,
}

impl SoundConcurrencyKind {
    pub fn limit(self) -> usize {
        match self {
            Self::Hit => HIT_SOUND_CONCURRENCY_LIMIT,
            Self::Default => DEFAULT_SOUND_CONCURRENCY_LIMIT,
            Self::HighFrequency => HIGH_FREQ_SOUND_CONCURRENCY_LIMIT,
        }
    }

    pub fn for_key(sound_key: &str) -> Self {
        match sound_key {
            "head_hit" | "flesh_hit" => Self::Hit,
            "shoot" | "shoot_3p" | "silence" | "silence_3p" => Self::HighFrequency,
            _ => Self::Default,
        }
    }
}

/// Computes effective audible distance in blocks after applying a silencer's `distance_addend`.
pub fn effective_sound_distance(base_distance: i32, silence_addend: i32) -> i32 {
    (base_distance + silence_addend).clamp(4, 256)
}

/// Computes TaCZ `SoundPlayManager.java:181,195` firing sound distance:
/// `64 * fire_multiplier` (normal) or `16 * silence_multiplier` (silenced).
pub fn gun_fire_sound_distance(silenced: bool, fire_mult: f32, silence_mult: f32, addend: i32) -> i32 {
    let base = if silenced {
        (16.0 * silence_mult.max(0.0)).round() as i32
    } else {
        (64.0 * fire_mult.max(0.0)).round() as i32
    };
    effective_sound_distance(base, addend)
}

/// Computes effective volume multiplier (`0.8` normal, `0.6` silenced).
pub fn effective_volume(base_volume: f32, silenced: bool) -> f32 {
    let mult = if silenced { 0.6 } else { 0.8 };
    (base_volume * mult).clamp(0.0, 4.0)
}

/// Computes TaCZ `GunSoundInstance.java:53-54` quadratic distance attenuation:
/// `volume * (1.0 - min(1.0, dist / sound_distance))^2`.
pub fn quadratic_attenuation_volume(volume: f32, dist: f32, sound_distance: f32) -> f32 {
    if volume <= 0.0 || sound_distance <= 0.0 {
        return 0.0;
    }
    let att = (1.0 - (dist.max(0.0) / sound_distance).min(1.0)).max(0.0);
    volume * att * att
}

/// Computes Horizon `SoundPlay::at` volume so linear distance attenuation (`16 * volume`)
/// reaches `distance` blocks while respecting the per-call gain cap (`4.0`).
pub fn world_sound_volume(base_volume: f32, distance: i32) -> f32 {
    if base_volume <= 0.0 {
        return 0.0;
    }
    let range_scale = (distance.clamp(4, 256) as f32 / 16.0).max(1.0);
    (base_volume * range_scale).clamp(0.0, 4.0)
}

/// Resolves `SoundData.java:73-89`: entry value replaces fallback when present, plus symmetric
/// random range `[-range, +range]`.
pub fn resolve_sound_param(
    entry_val: Option<f32>,
    fallback: f32,
    random_range: f32,
    unit_rand_01: f32,
    min_floor: f32,
) -> f32 {
    let mut v = entry_val.unwrap_or(fallback);
    if random_range > 0.0 {
        v += (unit_rand_01.clamp(0.0, 1.0) * 2.0 - 1.0) * random_range;
    }
    v.max(min_floor)
}

/// Evicts oldest items from `list` while `list.len() >= max` before inserting a new sound handle.
fn enforce_cap<T>(list: &mut Vec<T>, max: usize, mut on_evict: impl FnMut(T)) {
    while list.len() >= max && !list.is_empty() {
        on_evict(list.remove(0));
    }
}

/// Maps TaCZ sound keys to native Horizon/Minecraft sound events and pitch for `player_play_sound`.
pub fn horizon_fallback_sound_event(sound_key: &str) -> (&'static str, f32) {
    match sound_key {
        "shoot" => ("minecraft:entity.firework_rocket.blast", 1.4),
        "silence" => ("minecraft:entity.firework_rocket.blast", 2.0),
        "reload_empty" | "reload_tactical" => ("minecraft:item.crossbow.loading_end", 1.0),
        "dry_fire" => ("tacz:gun", 1.0),
        "target_block_hit" => ("tacz:target_block_hit", 1.0),
        "fire_select" => ("minecraft:ui.button.click", 1.5),
        "draw" => ("minecraft:item.armor.equip_iron", 1.3),
        "bolt" => ("minecraft:item.crossbow.loading_middle", 1.4),
        "head_hit" => ("minecraft:entity.experience_orb.pickup", 1.8),
        "flesh_hit" => ("minecraft:entity.arrow.hit", 1.1),
        "kill" => ("minecraft:entity.arrow.hit_player", 1.2),
        "melee_push" => ("minecraft:entity.player.attack.knockback", 1.0),
        _ => ("minecraft:block.lever.click", 1.2),
    }
}

/// Tracks active and interruptible gunpack sound handles without external C/audio deps.
#[derive(Clone, Debug)]
pub struct SoundPlayManager {
    pub active_interruptible: Vec<SoundRef>,
    pub active_handles: Vec<SoundRef>,
    /// Per-`(entity_id, sound_key)` active sound handles (`SoundConfig.java:16-22`).
    active_by_key: std::collections::HashMap<(i32, String), Vec<SoundRef>>,
    /// Matches `SoundPlayManager.DRY_SOUND_TRACK` (`SoundPlayManager.java:50, 203-218`):
    /// prevents machine-gunning dry-fire clicks while holding trigger on an empty gun.
    pub dry_sound_ready: bool,
    rng_state: u64,
}

impl Default for SoundPlayManager {
    fn default() -> Self {
        Self {
            active_interruptible: Vec::new(),
            active_handles: Vec::new(),
            active_by_key: std::collections::HashMap::new(),
            dry_sound_ready: true,
            rng_state: 0x517C_C1B7_2722_0A95,
        }
    }
}

impl SoundPlayManager {
    fn next_unit(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 40) as f32) / ((1u64 << 24) as f32)
    }
    /// Returns `true` once per dry-fire press until [`reset_dry_fire_sound`] is called.
    #[inline]
    pub fn consume_dry_fire_gate(&mut self) -> bool {
        if self.dry_sound_ready {
            self.dry_sound_ready = false;
            true
        } else {
            false
        }
    }

    /// Re-arms the dry-fire sound gate (`SoundPlayManager.resetDryFireSound`).
    #[inline]
    pub fn reset_dry_fire_sound(&mut self) {
        self.dry_sound_ready = true;
    }

    /// Stops all currently playing interruptible sounds (reload, inspect, draw).
    pub fn stop_interruptible(&mut self, host: Option<&dyn ClientHost>) {
        if let Some(h) = host {
            for sref in &self.active_interruptible {
                let _ = sref.stop(h);
            }
        }
        self.active_interruptible.clear();
    }

    /// Stops all tracked gun sound handles (used on world leave, death, or full reset).
    pub fn stop_all(&mut self, host: Option<&dyn ClientHost>) {
        if let Some(h) = host {
            for sref in &self.active_handles {
                let _ = sref.stop(h);
            }
            for sref in &self.active_interruptible {
                let _ = sref.stop(h);
            }
        }
        self.active_handles.clear();
        self.active_interruptible.clear();
        self.active_by_key.clear();
    }

    /// Returns the number of currently tracked interruptible sound handles.
    #[inline]
    pub fn interruptible_count(&self) -> usize {
        self.active_interruptible.len()
    }

    /// Prunes finished handles and stops the oldest sound if `MAX_CONCURRENT_SOUNDS` is reached.
    fn prune_and_cap(&mut self, host: &dyn ClientHost, entity_id: i32, sound_key: &str) {
        self.active_handles
            .retain(|s| s.state(host) != Some(SoundState::Stopped));
        self.active_interruptible
            .retain(|s| s.state(host) != Some(SoundState::Stopped));
        self.active_by_key.retain(|_, list| {
            list.retain(|s| s.state(host) != Some(SoundState::Stopped));
            !list.is_empty()
        });
        let per_limit = SoundConcurrencyKind::for_key(sound_key).limit();
        if let Some(bucket) = self.active_by_key.get_mut(&(entity_id, sound_key.to_owned())) {
            enforce_cap(bucket, per_limit, |old| {
                let _ = old.stop(host);
            });
        }
        enforce_cap(&mut self.active_handles, MAX_CONCURRENT_SOUNDS, |old| {
            let _ = old.stop(host);
        });
    }

    /// Plays a relative/listener-attached sound (UI clicks, hitmarkers, kill chimes).
    #[allow(clippy::too_many_arguments)]
    pub fn play_gun_sound(
        &mut self,
        host: Option<&dyn ClientHost>,
        assets: &mut ClientAssetStore,
        gun_display: Option<&GunDisplay>,
        sound_key: &str,
        volume: f32,
        pitch: f32,
        interruptible: bool,
    ) -> bool {
        self.play_gun_sound_at(
            host,
            assets,
            gun_display,
            sound_key,
            volume,
            pitch,
            interruptible,
            None,
            16,
        )
    }

    /// Resolves a sound key from `gun_display.sounds`, decodes its `.ogg` from [`ClientAssetStore`],
    /// and plays it via `ClientHost::play_local_pcm` — 3D-positioned with linear distance
    /// attenuation when `position` is `Some([x, y, z])`, or listener-relative when `None`.
    #[allow(clippy::too_many_arguments)]
    pub fn play_gun_sound_at(
        &mut self,
        host: Option<&dyn ClientHost>,
        assets: &mut ClientAssetStore,
        gun_display: Option<&GunDisplay>,
        sound_key: &str,
        volume: f32,
        pitch: f32,
        interruptible: bool,
        position: Option<[f64; 3]>,
        distance: i32,
    ) -> bool {
        let mut resolved_id = None;
        let mut entry_vol: Option<f32> = None;
        let mut entry_pitch: Option<f32> = None;
        let mut vol_rand = 0.0f32;
        let mut pitch_rand = 0.0f32;
        if let Some(disp) = gun_display
            && let Some(entry) = disp.sounds.get(sound_key)
        {
            resolved_id = Some(entry.id.clone());
            // Match `SoundData.java:73-89`: explicit entry values replace fallback rather than multiplying.
            entry_vol = Some(entry.volume);
            entry_pitch = Some(entry.pitch);
            vol_rand = entry.volume_random_range;
            pitch_rand = entry.pitch_random_range;
        }
        if resolved_id.is_none() {
            let fallback = match sound_key {
                "dry_fire" => "tacz:dry_fire",
                "fire_select" => "tacz:fire_select",
                "head_hit" => "tacz:head_hit",
                "flesh_hit" => "tacz:flesh_hit",
                "kill" => "tacz:kill",
                other => other,
            };
            resolved_id = ResourceId::parse_with_default(fallback, "tacz").ok();
        }
        let Some(id) = resolved_id else {
            return false;
        };

        let rv = self.next_unit();
        let rp = self.next_unit();
        let base_vol = resolve_sound_param(entry_vol, volume, vol_rand, rv, 0.0).clamp(0.0, 4.0);
        let final_vol = if position.is_some() {
            world_sound_volume(base_vol, distance)
        } else {
            base_vol
        };
        let final_pitch = resolve_sound_param(entry_pitch, pitch, pitch_rand, rp, 1e-4).clamp(0.5, 2.0);
        let build_play = |ev: &str, p: f32| {
            let play = match position {
                Some(pos) => SoundPlay::at(ev, SoundSource::Players, pos),
                None => {
                    let mut u = SoundPlay::ui(ev);
                    u.source = SoundSource::Players;
                    u
                }
            };
            play.with_volume(final_vol).with_pitch(p)
        };

        if let Some(pcm) = assets.get_decoded_sound(&id) {
            if interruptible {
                self.stop_interruptible(host);
            }
            if let Some(h) = host {
                self.prune_and_cap(h, 0, sound_key);
                let play = build_play(&id.to_string(), final_pitch);
                if let Some(sref) = h.play_local_pcm(
                    &play,
                    &pcm.samples,
                    pcm.sample_rate,
                    pcm.channels,
                    0,
                    0,
                ) {
                    self.active_handles.push(sref);
                    self.active_by_key
                        .entry((0, sound_key.to_owned()))
                        .or_default()
                        .push(sref);
                    if interruptible {
                        self.active_interruptible.push(sref);
                    }
                }
            }
            return true;
        }

        if let Some(h) = host {
            self.prune_and_cap(h, 0, sound_key);
            let (ev, fb_pitch) = horizon_fallback_sound_event(sound_key);
            let play = build_play(ev, (final_pitch * fb_pitch).clamp(0.5, 2.0));
            if let Some(sref) = h.play_local_sound(&play, 0) {
                self.active_handles.push(sref);
                self.active_by_key
                    .entry((0, sound_key.to_owned()))
                    .or_default()
                    .push(sref);
                if interruptible {
                    self.active_interruptible.push(sref);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_silencer_distance_and_volume_attenuation() {
        assert_eq!(effective_sound_distance(64, -40), 24);
        assert_eq!(effective_sound_distance(16, -20), 4);
        assert!((effective_volume(1.0, false) - 0.8).abs() < 1e-6);
        assert!((effective_volume(1.0, true) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn world_sound_volume_scales_for_distance_and_clamps() {
        assert_eq!(world_sound_volume(0.0, 64), 0.0);
        assert!((world_sound_volume(0.8, 16) - 0.8).abs() < 1e-6);
        assert!((world_sound_volume(0.8, 32) - 1.6).abs() < 1e-6);
        assert!((world_sound_volume(0.8, 128) - 4.0).abs() < 1e-6);
    }

    #[test]
    fn enforce_cap_evicts_oldest_handles() {
        let mut active: Vec<u32> = (0..MAX_CONCURRENT_SOUNDS as u32).collect();
        let mut evicted = Vec::new();
        enforce_cap(&mut active, MAX_CONCURRENT_SOUNDS, |v| evicted.push(v));
        assert_eq!(evicted, vec![0]);
        assert_eq!(active.len(), MAX_CONCURRENT_SOUNDS - 1);
        assert_eq!(active[0], 1);
    }

    #[test]
    fn stop_interruptible_without_host_clears_handles() {
        let mut mgr = SoundPlayManager::default();
        mgr.stop_interruptible(None);
        assert!(mgr.active_interruptible.is_empty());
        assert_eq!(mgr.interruptible_count(), 0);
        mgr.stop_all(None);
        assert!(mgr.active_handles.is_empty());
        assert_eq!(mgr.interruptible_count(), 0);
    }

    #[test]
    fn dry_fire_gate_fires_once_until_reset_matching_java() {
        let mut mgr = SoundPlayManager::default();
        assert!(mgr.consume_dry_fire_gate());
        assert!(!mgr.consume_dry_fire_gate());
        mgr.reset_dry_fire_sound();
        assert!(mgr.consume_dry_fire_gate());
        assert_eq!(DEFAULT_UNLOAD_SOUND, "tacz:attachments/attachment_general_uninstall");
    }

    #[test]
    fn batch_d_sound_distance_quadratic_attenuation_replace_and_concurrency() {
        assert_eq!(gun_fire_sound_distance(false, 1.0, 1.0, 0), 64);
        assert_eq!(gun_fire_sound_distance(true, 1.0, 1.0, 0), 16);
        assert_eq!(gun_fire_sound_distance(true, 1.0, 1.5, 0), 24);
        assert!((quadratic_attenuation_volume(1.0, 32.0, 64.0) - 0.25).abs() < 1e-6);
        assert_eq!(quadratic_attenuation_volume(1.0, 80.0, 64.0), 0.0);
        // Entry value replaces fallback instead of multiplying; random range adds symmetrically.
        assert!((resolve_sound_param(Some(0.4), 0.8, 0.0, 0.5, 0.0) - 0.4).abs() < 1e-6);
        assert!((resolve_sound_param(Some(0.5), 1.0, 0.2, 1.0, 0.0) - 0.7).abs() < 1e-6);
        assert!((resolve_sound_param(Some(0.5), 1.0, 0.2, 0.0, 0.0) - 0.3).abs() < 1e-6);
        assert_eq!(SoundConcurrencyKind::for_key("head_hit").limit(), 1);
        assert_eq!(SoundConcurrencyKind::for_key("reload_empty").limit(), 2);
        assert_eq!(SoundConcurrencyKind::for_key("shoot").limit(), 4);
    }
}
