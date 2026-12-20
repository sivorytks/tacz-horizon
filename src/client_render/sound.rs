//! Gunpack sound manager (`SoundPlayManager`): silencer attenuation, 3D positional playback,
//! concurrency cap (`MAX_CONCURRENT_SOUNDS`), interruptible sound tracking, and gunpack `.ogg`
//! PCM playback via Horizon SDK `ClientHost::play_local_pcm`.

use mod_api::{ClientHost, SoundEffects, SoundPlay, SoundRef, SoundSource, SoundState};

use super::display_data::{ClientAssetStore, GunDisplay};
use crate::gunpack::ResourceId;

/// `SoundPlayManager.DEFAULT_UNLOAD_SOUND` (`SoundPlayManager.java:45`).
pub const DEFAULT_UNLOAD_SOUND: &str = "tacz:attachments/attachment_general_uninstall";

/// `SoundConfig` concurrency defaults referenced by `SoundPlayManager.java`.
pub const MAX_CONCURRENT_SOUNDS: usize = 16;

/// Selects Horizon `c666da0+` acoustic filtering & reverb sends for firearm sound events.
/// Returns `SoundEffects::NONE` for non-gunshot sounds so reloads/UI stay dry and crisp.
pub fn shot_acoustics(sound_key: &str, enclosed: bool, y: f64) -> SoundEffects {
    let is_silenced = sound_key.starts_with("silence");
    let is_shoot = is_silenced || sound_key.starts_with("shoot");
    if !is_shoot {
        return SoundEffects::NONE;
    }
    if is_silenced {
        return SoundEffects {
            gain: 1.0,
            direct: 1.0,
            lowpass: 6500.0,
            highpass: 0.0,
            room: if enclosed { 0.16 } else { 0.04 },
            hall: if enclosed && y < 55.0 { 0.08 } else { 0.0 },
            cavern: 0.0,
            reverb_lowpass: 4500.0,
        };
    }
    if !enclosed {
        // Subtle open-field tail.
        return SoundEffects {
            gain: 1.0,
            direct: 1.0,
            lowpass: 20_000.0,
            highpass: 0.0,
            room: 0.04,
            hall: 0.06,
            cavern: 0.0,
            reverb_lowpass: 8000.0,
        };
    }
    if y < 55.0 {
        // Underground cavern: deep echo.
        SoundEffects {
            gain: 1.0,
            direct: 1.0,
            lowpass: 18_500.0,
            highpass: 0.0,
            room: 0.25,
            hall: 0.28,
            cavern: 0.48,
            reverb_lowpass: 4200.0,
        }
    } else {
        // Indoors / room: tight punchy reflection.
        SoundEffects {
            gain: 1.0,
            direct: 1.0,
            lowpass: 19_000.0,
            highpass: 0.0,
            room: 0.42,
            hall: 0.14,
            cavern: 0.0,
            reverb_lowpass: 6500.0,
        }
    }
}

/// Checks whether the listener currently has a solid block ceiling within 16 blocks overhead.
fn is_enclosed_above(host: &dyn ClientHost, pos: [f64; 3]) -> bool {
    let Some(level) = host.local_player().and_then(|p| p.entity().level(host)) else {
        return false;
    };
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    for dy in 1..=16 {
        if let Some(state) = level.block_state(host, [bx, by + dy, bz])
            && let Some(name) = host.block_state_string(state)
            && !name.starts_with("minecraft:air")
            && !name.starts_with("minecraft:cave_air")
            && !name.starts_with("minecraft:void_air")
        {
            return true;
        }
    }
    false
}

/// Computes effective audible distance in blocks after applying a silencer's `distance_addend`.
pub fn effective_sound_distance(base_distance: i32, silence_addend: i32) -> i32 {
    (base_distance + silence_addend).clamp(4, 256)
}

/// Computes effective volume multiplier (`0.8` normal, `0.6` silenced).
pub fn effective_volume(base_volume: f32, silenced: bool) -> f32 {
    let mult = if silenced { 0.6 } else { 0.8 };
    (base_volume * mult).clamp(0.0, 4.0)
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
    /// Matches `SoundPlayManager.DRY_SOUND_TRACK` (`SoundPlayManager.java:50, 203-218`):
    /// prevents machine-gunning dry-fire clicks while holding trigger on an empty gun.
    pub dry_sound_ready: bool,
}

impl Default for SoundPlayManager {
    fn default() -> Self {
        Self {
            active_interruptible: Vec::new(),
            active_handles: Vec::new(),
            dry_sound_ready: true,
        }
    }
}

impl SoundPlayManager {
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
    }

    /// Returns the number of currently tracked interruptible sound handles.
    #[inline]
    pub fn interruptible_count(&self) -> usize {
        self.active_interruptible.len()
    }

    /// Prunes finished handles and stops the oldest sound if `MAX_CONCURRENT_SOUNDS` is reached.
    fn prune_and_cap(&mut self, host: &dyn ClientHost) {
        self.active_handles
            .retain(|s| s.state(host) != Some(SoundState::Stopped));
        self.active_interruptible
            .retain(|s| s.state(host) != Some(SoundState::Stopped));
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
        let mut entry_vol = 1.0f32;
        let mut entry_pitch = 1.0f32;
        if let Some(disp) = gun_display
            && let Some(entry) = disp.sounds.get(sound_key)
        {
            resolved_id = Some(entry.id.clone());
            entry_vol = entry.volume;
            entry_pitch = entry.pitch;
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

        let base_vol = (volume * entry_vol).clamp(0.0, 4.0);
        let final_vol = if position.is_some() {
            world_sound_volume(base_vol, distance)
        } else {
            base_vol
        };
        let final_pitch = (pitch * entry_pitch).clamp(0.5, 2.0);
        let effects = if let (Some(h), Some(pos)) = (host, position) {
            shot_acoustics(sound_key, is_enclosed_above(h, pos), pos[1])
        } else {
            shot_acoustics(sound_key, false, 64.0)
        };
        let build_play = |ev: &str, p: f32| {
            let mut play = match position {
                Some(pos) => SoundPlay::at(ev, SoundSource::Players, pos),
                None => {
                    let mut u = SoundPlay::ui(ev);
                    u.source = SoundSource::Players;
                    u
                }
            };
            play = play.with_volume(final_vol).with_pitch(p);
            if effects.valid() {
                play = play.with_effects(effects);
            }
            play
        };

        if let Some(pcm) = assets.get_decoded_sound(&id) {
            if interruptible {
                self.stop_interruptible(host);
            }
            if let Some(h) = host {
                self.prune_and_cap(h);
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
                    if interruptible {
                        self.active_interruptible.push(sref);
                    }
                }
            }
            return true;
        }

        if let Some(h) = host {
            self.prune_and_cap(h);
            let (ev, fb_pitch) = horizon_fallback_sound_event(sound_key);
            let play = build_play(ev, (final_pitch * fb_pitch).clamp(0.5, 2.0));
            if let Some(sref) = h.play_local_sound(&play, 0) {
                self.active_handles.push(sref);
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
    fn shot_acoustics_selects_valid_reverb_and_filter_profiles() {
        let dry = shot_acoustics("reload_tactical", true, 30.0);
        assert_eq!(dry, SoundEffects::NONE);
        let outdoor = shot_acoustics("shoot", false, 70.0);
        let indoor = shot_acoustics("shoot", true, 70.0);
        let cave = shot_acoustics("shoot", true, 20.0);
        let silenced = shot_acoustics("silence", true, 70.0);
        for e in [dry, outdoor, indoor, cave, silenced] {
            assert!(e.valid(), "invalid SoundEffects: {e:?}");
        }
        assert!(indoor.room > outdoor.room);
        assert!(cave.cavern > indoor.cavern);
        assert!(silenced.lowpass < outdoor.lowpass);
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
}
