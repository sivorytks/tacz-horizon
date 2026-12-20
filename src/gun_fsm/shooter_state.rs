//! Ephemeral per-shooter runtime state (`ShooterState` and `ReloadState`) shared between
//! server authority and client-side prediction.

/// Reload phase state machine matching TaCZ `ReloadState.StateType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReloadState {
    #[default]
    NotReloading,
    EmptyReloadFeeding,
    EmptyReloadFinishing,
    TacticalReloadFeeding,
    TacticalReloadFinishing,
}

impl ReloadState {
    #[inline]
    pub fn is_reloading(self) -> bool {
        !matches!(self, Self::NotReloading)
    }

    #[inline]
    pub fn is_feeding(self) -> bool {
        matches!(
            self,
            Self::EmptyReloadFeeding | Self::TacticalReloadFeeding
        )
    }

    #[inline]
    pub fn is_finishing(self) -> bool {
        matches!(
            self,
            Self::EmptyReloadFinishing | Self::TacticalReloadFinishing
        )
    }

    #[inline]
    pub fn is_empty_reload(self) -> bool {
        matches!(self, Self::EmptyReloadFeeding | Self::EmptyReloadFinishing)
    }
}

/// Runtime state of a shooting entity (equivalent to TaCZ `ShooterDataHolder`).
#[derive(Clone, Debug, PartialEq)]
pub struct ShooterState {
    /// Synchronized base timestamp (ms) used to validate client shoot timestamps (`alpha` window).
    pub base_timestamp: i64,
    pub shoot_timestamp: i64,
    pub draw_timestamp: i64,
    pub reload_timestamp: i64,
    pub bolt_timestamp: i64,
    pub aiming_timestamp: i64,
    pub sprint_timestamp: i64,
    pub melee_timestamp: i64,
    pub heat_timestamp: i64,

    pub reload_state: ReloadState,
    pub is_bolting: bool,
    pub is_aiming: bool,
    pub aiming_progress: f32,
    pub sprint_time_s: f32,
    pub current_put_away_time_s: f32,
    pub melee_prep_ticks: i32,
    pub charge_progress: f32,
    pub is_crawling: bool,
    pub is_sneaking: bool,
    pub is_moving: bool,

    /// Remaining shots queued in an active burst cycle and next scheduled burst shot timestamp (ms).
    pub burst_remaining: u32,
    pub burst_next_shot_ms: i64,
    /// Monotonic shot counter matching `ShooterDataHolder.shootCount` (`LivingEntityMixin.java:230-233`).
    pub shoot_count: u64,
}

impl Default for ShooterState {
    fn default() -> Self {
        Self {
            base_timestamp: 0,
            shoot_timestamp: -1,
            draw_timestamp: -1,
            reload_timestamp: -1,
            bolt_timestamp: -1,
            aiming_timestamp: -1,
            sprint_timestamp: -1,
            melee_timestamp: -1,
            heat_timestamp: -1,
            reload_state: ReloadState::NotReloading,
            is_bolting: false,
            is_aiming: false,
            aiming_progress: 0.0,
            sprint_time_s: 0.0,
            current_put_away_time_s: 0.0,
            melee_prep_ticks: -1,
            charge_progress: 0.0,
            is_crawling: false,
            is_sneaking: false,
            is_moving: false,
            burst_remaining: 0,
            burst_next_shot_ms: -1,
            shoot_count: 0,
        }
    }
}

impl ShooterState {
    /// Resets transient gun actions when switching/drawing a firearm (`ShooterDataHolder.initialData`).
    pub fn reset_for_draw(&mut self, now_ms: i64, put_away_time_s: f32) {
        self.draw_timestamp = now_ms;
        self.heat_timestamp = now_ms;
        self.current_put_away_time_s = put_away_time_s.max(0.0);
        self.reload_state = ReloadState::NotReloading;
        self.is_bolting = false;
        self.is_aiming = false;
        self.aiming_progress = 0.0;
        self.melee_prep_ticks = -1;
        self.charge_progress = 0.0;
        self.burst_remaining = 0;
        self.burst_next_shot_ms = -1;
    }
}
