//! Gunpack sound manager (`SoundPlayManager`): silencer attenuation, interruptible sound
//! tracking, and gunpack `.ogg` PCM playback via Horizon SDK `ClientHost::play_local_pcm`.

use mod_api::{ClientHost, SoundPlay, SoundRef, SoundSource};

use super::display_data::{ClientAssetStore, GunDisplay};
use crate::gunpack::ResourceId;

pub const MAX_CONCURRENT_SOUNDS: usize = 16;

/// Computes effective audible distance in blocks after applying a silencer's `distance_addend`.
pub fn effective_sound_distance(base_distance: i32, silence_addend: i32) -> i32 {
    (base_distance + silence_addend).clamp(4, 256)
}

/// Computes effective volume multiplier (`0.8` normal, `0.6` silenced).
pub fn effective_volume(base_volume: f32, silenced: bool) -> f32 {
    let mult = if silenced { 0.6 } else { 0.8 };
    (base_volume * mult).clamp(0.0, 4.0)
}

/// Maps TaCZ sound keys to native Horizon/Minecraft sound events and pitch for `player_play_sound`.
pub fn horizon_fallback_sound_event(sound_key: &str) -> (&'static str, f32) {
    match sound_key {
        "shoot" => ("minecraft:entity.firework_rocket.blast", 1.4),
        "silence" => ("minecraft:entity.firework_rocket.blast", 2.0),
        "reload_empty" | "reload_tactical" => ("minecraft:item.crossbow.loading_end", 1.0),
        "dry_fire" => ("minecraft:block.lever.click", 1.8),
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

/// Tracks gunpack sound state and interruptible sound handles without external C/audio deps.
#[derive(Default)]
pub struct SoundPlayManager {
    pub active_interruptible: Vec<SoundRef>,
}

impl SoundPlayManager {
    /// Stops all currently playing interruptible sounds (reload, inspect, draw).
    pub fn stop_interruptible(&mut self, host: Option<&dyn ClientHost>) {
        if let Some(h) = host {
            for sref in &self.active_interruptible {
                let _ = sref.stop(h);
            }
        }
        self.active_interruptible.clear();
    }

    /// Resolves a sound key from `gun_display.sounds`, decodes its `.ogg` from [`ClientAssetStore`],
    /// and plays it via `ClientHost::play_local_pcm` (falling back to vanilla only if missing).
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

        let final_vol = (volume * entry_vol).clamp(0.0, 4.0);
        let final_pitch = (pitch * entry_pitch).clamp(0.5, 2.0);

        if let Some(pcm) = assets.get_decoded_sound(&id) {
            if interruptible {
                self.stop_interruptible(host);
            }
            if let Some(h) = host {
                let mut play = SoundPlay::ui(&id.to_string())
                    .with_volume(final_vol)
                    .with_pitch(final_pitch);
                play.source = SoundSource::Players;
                if let Some(sref) = h.play_local_pcm(
                    &play,
                    &pcm.samples,
                    pcm.sample_rate,
                    pcm.channels,
                    0,
                    0,
                ) && interruptible
                {
                    self.active_interruptible.push(sref);
                }
            }
            return true;
        }

        if let Some(h) = host {
            let (ev, fb_pitch) = horizon_fallback_sound_event(sound_key);
            let mut play = SoundPlay::ui(ev)
                .with_volume(final_vol)
                .with_pitch((final_pitch * fb_pitch).clamp(0.5, 2.0));
            play.source = SoundSource::Players;
            let _ = h.play_local_sound(&play, 0);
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
    fn stop_interruptible_without_host_clears_handles() {
        let mut mgr = SoundPlayManager::default();
        mgr.stop_interruptible(None);
        assert!(mgr.active_interruptible.is_empty());
    }
}
