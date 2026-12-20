//! Cohesive client subsystem state extracted from the monolithic `ClientRenderState`
//! so audio playback and HUD hit/kill feedback hold independent, short-lived locks.

use crate::client_render::crosshair::HitMarkerState;
use crate::client_render::hud::KillStreakState;
use crate::gunpack::ResourceId;

/// Independently locked HUD & feedback state (ammo reserve snapshot, hitmarkers, kill streak,
/// and one-shot empty-pack chat hint). Keeping this out of `ClientRenderState` ensures HUD draws
/// and `GunHurt`/`GunKill` packets never contend with model baking or animation updates.
#[derive(Clone, Debug, Default)]
pub struct HudFeedbackState {
    /// Ammo type of the held gun and how much of it the inventory holds, counted once per tick.
    pub reserve_ammo: Option<(ResourceId, u32)>,
    /// Creative mode keeps reserve ammo unlimited (`∞` in HUD).
    pub infinite_reserve: bool,
    pub hit_marker: HitMarkerState,
    pub kill_streak: KillStreakState,
    pub default_pack_hint_shown: bool,
}

impl HudFeedbackState {
    pub fn reset_session(&mut self) {
        self.reserve_ammo = None;
        self.infinite_reserve = false;
        self.hit_marker = HitMarkerState::default();
        self.kill_streak = KillStreakState::default();
    }
}
