//! Client-side firearm animation state machine (`GunAnimationStateContext`).

use std::collections::{BTreeMap, HashMap};

use super::anim_sm::{AnimSm, SmEnv, TrackOut};
use super::animation::{
    AnimLoopMode, BedrockAnimation, BedrockAnimationFile, BoneChannelSamples, BoneTimeline,
    BoneTransform, ObjectAnimationRunner, ease_out_quartic, lerp3, sample_anim_bone_channels,
    sample_timeline_channels, slerp_euler_zyx_deg,
};
use crate::gunpack::ResourceId;

/// The running Lua state machine, if the gun's script loaded (otherwise the built-in fallback runs).
#[derive(Default)]
pub struct SmSlot(pub Option<AnimSm>);

impl Clone for SmSlot {
    fn clone(&self) -> Self {
        SmSlot(None)
    }
}

impl std::fmt::Debug for SmSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SmSlot({})", if self.0.is_some() { "lua" } else { "none" })
    }
}

/// High-level client animation states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GunAnimState {
    #[default]
    Idle,
    Draw,
    PutAway,
    Shoot,
    ReloadEmpty,
    ReloadTactical,
    Inspect,
    InspectEmpty,
    Bolt,
    Melee,
}

/// Manages active Bedrock animation clips and state transitions for the held weapon.
#[derive(Clone, Debug, Default)]
pub struct GunAnimationStateContext {
    pub state: GunAnimState,
    pub runner: ObjectAnimationRunner,
    pub clips: BedrockAnimationFile,
    pub fallback_clips: Option<BedrockAnimationFile>,
    /// Gun data `put_away_time`: the holster clip is cut off there (some clips are much longer).
    pub put_away_limit_s: Option<f32>,
    /// The held gun's strike is a stock bash rather than a push.
    pub melee_uses_stock: bool,
    /// Original TaCZ Lua state machine (`assets/<ns>/scripts/*_state_machine.lua`).
    pub sm: SmSlot,
    /// Per-frame inputs the scripts query (`context:getAmmoCount()` ...).
    pub env: SmEnv,
    /// Tracks the Lua machine reported on its last update.
    pub tracks: Vec<TrackOut>,
    /// `(line, idx) -> (serial, last time)` for sound keyframe crossing detection.
    sound_marks: HashMap<(i64, i64), (i64, f32)>,
    /// Indices of `context:popShellFrom` calls since the last drain.
    pub shell_events: Vec<i64>,
    pub hide_crosshair: bool,
    last_move: String,
    /// Precompiled bone-indexed animation tables for the currently bound `BakedGeoModel`.
    bound_model_id: String,
    bound_root_idx: Option<usize>,
    bound_camera_idx: Option<usize>,
    clip_index: HashMap<String, usize>,
    compiled_clips: Vec<Vec<Option<BoneTimeline>>>,
    /// Resolved `(cur_clip_idx, prev_clip_idx)` parallel to `self.tracks` (refreshed once per `tick`).
    active_compiled: Vec<(Option<usize>, Option<usize>)>,
}

impl GunAnimationStateContext {
    /// Starts the gun's Lua state machine (`entry`, e.g. `tacz:default_state_machine_v2`).
    /// Returns false (keeping the built-in machine) if the script cannot be loaded.
    pub fn attach_state_machine(
        &mut self,
        scripts: &BTreeMap<ResourceId, String>,
        entry: &ResourceId,
        params: &serde_json::Value,
    ) -> bool {
        let shared = std::sync::Arc::new(super::anim_sm::script_map(scripts));
        self.attach_state_machine_shared(shared, entry, params)
    }

    /// Starts the gun's Lua state machine sharing a prebuilt `script_map` (`Arc`).
    pub fn attach_state_machine_shared(
        &mut self,
        scripts: std::sync::Arc<BTreeMap<ResourceId, String>>,
        entry: &ResourceId,
        params: &serde_json::Value,
    ) -> bool {
        let mut lengths: HashMap<String, f32> = HashMap::new();
        for file in std::iter::once(&self.clips).chain(self.fallback_clips.iter()) {
            for (name, anim) in &file.animations {
                lengths.entry(name.clone()).or_insert(anim.animation_length);
            }
        }
        match AnimSm::new_shared(scripts, entry, lengths, params, &self.env) {
            Ok(sm) => {
                self.sm = SmSlot(Some(sm));
                self.tracks.clear();
                self.active_compiled.clear();
                self.sound_marks.clear();
                self.shell_events.clear();
                self.last_move.clear();
                true
            }
            Err(e) => {
                log::warn!("[tacz] state machine '{entry}' failed to load: {e}");
                self.sm = SmSlot(None);
                false
            }
        }
    }

    /// Precompiles clip timelines indexed directly by `BakedGeoModel` bone index (`usize`),
    /// eliminating per-bone `HashMap<String, _>` hashing in the render loop.
    pub fn bind_model(&mut self, model: &super::bedrock_geo::BakedGeoModel) {
        if self.bound_model_id == model.identifier && !self.compiled_clips.is_empty() {
            return;
        }
        self.bound_model_id = model.identifier.clone();
        self.bound_root_idx = model
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("root"));
        self.bound_camera_idx = model
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("camera"));
        self.clip_index.clear();
        self.compiled_clips.clear();

        let bone_count = model.bones.len();
        let mut insert_clip = |name: &str, anim: &BedrockAnimation| {
            if self.clip_index.contains_key(name) {
                return;
            }
            let mut slots = vec![None; bone_count];
            for (bi, bone) in model.bones.iter().enumerate() {
                if let Some(tl) = anim.bones.get(&bone.name) {
                    slots[bi] = Some(tl.clone());
                }
            }
            let ci = self.compiled_clips.len();
            self.compiled_clips.push(slots);
            self.clip_index.insert(name.to_owned(), ci);
        };
        for (name, anim) in &self.clips.animations {
            insert_clip(name, anim);
        }
        if let Some(fb) = &self.fallback_clips {
            for (name, anim) in &fb.animations {
                insert_clip(name, anim);
            }
        }
        self.refresh_active_compiled();
    }

    fn refresh_active_compiled(&mut self) {
        self.active_compiled.clear();
        self.active_compiled.reserve(self.tracks.len());
        for t in &self.tracks {
            let cur = self.clip_index.get(&t.name).copied();
            let prev = if t.trans_dur > 0.0 && !t.prev_name.is_empty() {
                self.clip_index.get(&t.prev_name).copied()
            } else {
                None
            };
            self.active_compiled.push((cur, prev));
        }
    }

    fn sm_trigger(&mut self, input: &str) -> bool {
        let Some(sm) = self.sm.0.as_mut() else {
            return false;
        };
        if let Err(e) = sm.trigger(input) {
            log::warn!("[tacz] state machine trigger '{input}' failed: {e}");
            self.sm = SmSlot(None);
            return false;
        }
        true
    }

    /// Reports the movement kind (`idle`/`walk`/`run`) to the machine when it changes.
    pub fn set_movement(&mut self, kind: &str) {
        if self.last_move != kind {
            self.last_move = kind.to_owned();
            self.sm_trigger(kind);
        }
    }

    fn clip(&self, name: &str) -> Option<&BedrockAnimation> {
        self.clips
            .animations
            .get(name)
            .or_else(|| self.fallback_clips.as_ref().and_then(|f| f.animations.get(name)))
    }

    /// Pose of `bone` from the Lua tracks: later non-blending tracks override earlier ones
    /// per-channel (`position`, `rotation`, `scale` independently), while blending tracks
    /// (walk, run, shoot kick) are added on top.
    fn sm_sample_bone(&self, bone: &str) -> BoneTransform {
        self.sm_sample_bone_with_ads(bone, None)
    }

    fn sm_sample_bone_with_ads_generic(
        &self,
        bone_idx: Option<usize>,
        bone_name: &str,
        ads_dampen: Option<f32>,
    ) -> BoneTransform {
        let mut result = BoneTransform::default();
        let mut add = BoneTransform::default();
        let blend_scale = ads_dampen.map(|ads| 1.0 - ads.clamp(0.0, 1.0) * 0.92);
        let use_indexed = bone_idx.is_some() && self.active_compiled.len() == self.tracks.len();

        for (ti, t) in self.tracks.iter().enumerate() {
            let cur_ch = if use_indexed {
                let bi = bone_idx.unwrap_or(0);
                self.active_compiled[ti]
                    .0
                    .and_then(|ci| self.compiled_clips.get(ci)?.get(bi)?.as_ref())
                    .map(|tl| sample_timeline_channels(tl, t.time))
                    .unwrap_or_default()
            } else {
                self.clip(&t.name)
                    .map(|c| sample_anim_bone_channels(c, bone_name, t.time))
                    .unwrap_or_default()
            };

            let (base_pos, base_rot, base_scale) = if t.blending {
                ([0.0; 3], [0.0; 3], [1.0, 1.0, 1.0])
            } else {
                (result.position, result.rotation, result.scale)
            };

            let eff = if t.trans_dur > 0.0 && !t.prev_name.is_empty() {
                let prev_ch = if use_indexed {
                    let bi = bone_idx.unwrap_or(0);
                    self.active_compiled[ti]
                        .1
                        .and_then(|ci| self.compiled_clips.get(ci)?.get(bi)?.as_ref())
                        .map(|tl| sample_timeline_channels(tl, t.prev_time))
                        .unwrap_or_default()
                } else {
                    self.clip(&t.prev_name)
                        .map(|p| sample_anim_bone_channels(p, bone_name, t.prev_time))
                        .unwrap_or_default()
                };
                let a = ease_out_quartic(t.trans_t / t.trans_dur);
                let blend_vec = |prev: Option<[f32; 3]>, cur: Option<[f32; 3]>, base: [f32; 3]| {
                    match (prev, cur) {
                        (None, None) => None,
                        (Some(p), Some(c)) => Some(lerp3(p, c, a)),
                        (Some(p), None) => Some(lerp3(p, base, a)),
                        (None, Some(c)) => Some(lerp3(base, c, a)),
                    }
                };
                let blend_rot = |prev: Option<[f32; 3]>, cur: Option<[f32; 3]>, base: [f32; 3]| {
                    match (prev, cur) {
                        (None, None) => None,
                        (Some(p), Some(c)) => Some(slerp_euler_zyx_deg(p, c, a)),
                        (Some(p), None) => Some(slerp_euler_zyx_deg(p, base, a)),
                        (None, Some(c)) => Some(slerp_euler_zyx_deg(base, c, a)),
                    }
                };
                BoneChannelSamples {
                    position: blend_vec(prev_ch.position, cur_ch.position, base_pos),
                    rotation: blend_rot(prev_ch.rotation, cur_ch.rotation, base_rot),
                    scale: blend_vec(prev_ch.scale, cur_ch.scale, base_scale),
                }
            } else {
                cur_ch
            };

            if t.blending {
                let weight = match (ads_dampen, blend_scale) {
                    (Some(ads), Some(bs)) => {
                        // Keep shoot kick crisp while dampening idle/walk sway strongly during ADS.
                        if t.name.starts_with("shoot") {
                            1.0 - ads.clamp(0.0, 1.0) * 0.45
                        } else {
                            bs
                        }
                    }
                    _ => 1.0,
                };
                if let Some(p) = eff.position {
                    for i in 0..3 {
                        add.position[i] += p[i] * weight;
                    }
                }
                if let Some(r) = eff.rotation {
                    for i in 0..3 {
                        add.rotation[i] += r[i] * weight;
                    }
                }
                if let Some(s) = eff.scale {
                    for i in 0..3 {
                        add.scale[i] *= 1.0 + (s[i] - 1.0) * weight;
                    }
                }
            } else {
                if let Some(p) = eff.position {
                    result.position = p;
                }
                if let Some(r) = eff.rotation {
                    result.rotation = r;
                }
                if let Some(s) = eff.scale {
                    result.scale = s;
                }
            }
        }
        for i in 0..3 {
            result.position[i] += add.position[i];
            result.rotation[i] += add.rotation[i];
            result.scale[i] *= add.scale[i];
        }
        result
    }

    fn sm_sample_bone_with_ads(&self, bone: &str, ads_dampen: Option<f32>) -> BoneTransform {
        let idx = if bone.eq_ignore_ascii_case("camera") {
            self.bound_camera_idx
        } else if bone.eq_ignore_ascii_case("root") {
            self.bound_root_idx
        } else {
            None
        };
        self.sm_sample_bone_with_ads_generic(idx, bone, ads_dampen)
    }

    /// Sound keyframes crossed by the tracks since the previous update.
    fn sm_collect_sounds(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = Vec::new();
        for t in &self.tracks {
            let key = (t.line, t.idx);
            seen.push(key);
            let from = match self.sound_marks.get(&key) {
                Some(&(serial, last)) if serial == t.serial => last,
                _ => -1e-4,
            };
            if let Some(clip) = self.clip(&t.name) {
                let wrapped = t.time < from;
                for (kt, effect) in &clip.sound_effects {
                    let hit = if wrapped {
                        (*kt > from && *kt <= t.length) || *kt <= t.time
                    } else {
                        *kt > from && *kt <= t.time
                    };
                    if hit {
                        out.push(effect.clone());
                    }
                }
            }
            self.sound_marks.insert(key, (t.serial, t.time));
        }
        self.sound_marks.retain(|k, _| seen.contains(k));
        out
    }

    /// Derives the coarse [`GunAnimState`] from what the main tracks are playing.
    fn sm_derive_state(&mut self) {
        let mut state = GunAnimState::Idle;
        for t in self.tracks.iter().filter(|t| !t.blending) {
            let n = t.name.as_str();
            let s = if n.starts_with("put_away") {
                GunAnimState::PutAway
            } else if n.starts_with("reload") {
                if n.contains("empty") {
                    GunAnimState::ReloadEmpty
                } else {
                    GunAnimState::ReloadTactical
                }
            } else if n.starts_with("inspect") {
                if n.contains("empty") {
                    GunAnimState::InspectEmpty
                } else {
                    GunAnimState::Inspect
                }
            } else if n == "draw" {
                GunAnimState::Draw
            } else if n.starts_with("bolt") {
                GunAnimState::Bolt
            } else if n.starts_with("melee") {
                GunAnimState::Melee
            } else {
                continue;
            };
            state = s;
        }
        let put_away_track = self
            .tracks
            .iter()
            .find(|t| t.name.starts_with("put_away"));
        let put_away_done = match put_away_track {
            Some(t) => t.time >= t.length - 1e-3,
            None => true,
        };
        if state == GunAnimState::PutAway || put_away_track.is_some() {
            self.state = GunAnimState::PutAway;
            self.runner.finished = put_away_done;
        } else {
            self.state = state;
        }
        self.env.reload_state = match self.state {
            GunAnimState::ReloadTactical => 1,
            GunAnimState::ReloadEmpty => 3,
            _ => 0,
        };
    }

    pub fn set_clips(
        &mut self,
        clips: BedrockAnimationFile,
        fallback_clips: Option<BedrockAnimationFile>,
    ) {
        self.clips = clips;
        self.fallback_clips = fallback_clips;
        self.bound_model_id.clear();
        self.clip_index.clear();
        self.compiled_clips.clear();
        self.active_compiled.clear();
        self.runner.base = None;
        self.state = GunAnimState::Idle;
        if let Some((name, mut anim)) = self.find_clip(&["idle", "static_idle"]) {
            anim.loop_mode = AnimLoopMode::Loop;
            // Idle keeps running underneath: bones a playing clip (`shoot`, ...) does not animate keep
            // their idle pose instead of snapping to the bind pose (TaCZ's blending track).
            let mut base = ObjectAnimationRunner::default();
            base.play(name.clone(), anim.clone(), 0.0);
            self.runner.base = Some(Box::new(base));
            self.runner.play(name, anim, 0.0);
        }
    }

    pub fn is_reloading(&self) -> bool {
        matches!(
            self.state,
            GunAnimState::ReloadEmpty | GunAnimState::ReloadTactical
        )
    }

    pub fn is_inspecting(&self) -> bool {
        matches!(
            self.state,
            GunAnimState::Inspect | GunAnimState::InspectEmpty
        )
    }

    /// Returns `true` when starting an inspect animation is permitted (only from Idle, matching TaCZ `clientStateLock`).
    pub fn can_start_inspect(&self) -> bool {
        self.state == GunAnimState::Idle
    }

    /// Interrupts an active inspect animation (e.g. when starting ADS or opening the Refit screen).
    pub fn interrupt_inspect_for_aim(&mut self) -> bool {
        if !self.is_inspecting() {
            return false;
        }
        self.hide_crosshair = false;
        if let Some(sm) = self.sm.0.as_mut() {
            let saved_aim_progress = self.env.aim_progress;
            if self.env.aim_progress <= 0.0 {
                self.env.aim_progress = 0.01;
            }
            sm.set_env(&self.env);
            let _ = sm.trigger("aim_interrupt");
            // Restore actual progress immediately so subsequent ticks do not see a fake aim value.
            self.env.aim_progress = saved_aim_progress;
            sm.set_env(&self.env);
            // Snap emitted tracks immediately (e.g. when opening Refit while `host.playing()` is false).
            let _ = self.tick(0.0);
            self.state = GunAnimState::Idle;
            return true;
        }
        self.play_idle();
        true
    }

    /// Cancels an active inspect animation immediately (e.g. when opening the Refit screen).
    pub fn cancel_inspect(&mut self) -> bool {
        self.interrupt_inspect_for_aim()
    }

    /// Triggers fire-mode selector animation (`INPUT_FIRE_SELECT`), interrupting inspect if supported by the script.
    pub fn trigger_fire_select(&mut self) {
        self.hide_crosshair = false;
        let _ = self.sm_trigger("fire_select");
    }

    /// Clears all running animations/tracks (e.g. on player death or leaving the world).
    pub fn reset(&mut self) {
        self.state = GunAnimState::Idle;
        self.runner = ObjectAnimationRunner::default();
        self.sm = SmSlot(None);
        self.tracks.clear();
        self.active_compiled.clear();
        self.bound_model_id.clear();
        self.clip_index.clear();
        self.compiled_clips.clear();
        self.bound_root_idx = None;
        self.bound_camera_idx = None;
        self.sound_marks.clear();
        self.shell_events.clear();
        self.hide_crosshair = false;
        self.last_move.clear();
        self.env.reload_state = 0;
    }

    fn find_clip(&self, candidates: &[&str]) -> Option<(String, super::animation::BedrockAnimation)> {
        for name in candidates {
            if let Some(a) = self.clips.animations.get(*name) {
                return Some(((*name).to_owned(), a.clone()));
            }
        }
        if let Some(fb) = &self.fallback_clips {
            for name in candidates {
                if let Some(a) = fb.animations.get(*name) {
                    return Some(((*name).to_owned(), a.clone()));
                }
            }
        }
        None
    }

    pub fn play_idle(&mut self) {
        self.state = GunAnimState::Idle;
        if let Some((name, mut anim)) = self.find_clip(&["idle", "static_idle"]) {
            anim.loop_mode = AnimLoopMode::Loop;
            self.runner.play(name, anim, 0.12);
        }
    }

    pub fn trigger_draw(&mut self) {
        self.state = GunAnimState::Draw;
        self.runner.finished = false;
        if self.sm_trigger("draw") {
            return;
        }
        if let Some((name, mut anim)) = self.find_clip(&["draw"]) {
            anim.loop_mode = AnimLoopMode::Once;
            // Equipping a weapon starts immediately from t=0 (off-screen/lowered) without blending from idle.
            self.runner.play(name, anim, 0.0);
        }
    }

    /// Starts the `put_away` clip when holstering or switching away from a firearm.
    /// Returns `true` if a `put_away` clip exists and was started.
    pub fn trigger_put_away(&mut self) -> bool {
        if let Some(limit) = self.put_away_limit_s
            && limit <= 0.01
        {
            return false;
        }
        if let Some(sm) = self.sm.0.as_mut() {
            if let Some(limit) = self.put_away_limit_s {
                self.env.put_away_time = limit as f64;
            }
            sm.set_env(&self.env);
            self.state = GunAnimState::PutAway;
            self.runner.finished = false;
            return self.sm_trigger("put_away");
        }
        if let Some((name, mut anim)) = self.find_clip(&["put_away"]) {
            self.state = GunAnimState::PutAway;
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.06);
            true
        } else {
            false
        }
    }

    pub fn trigger_shoot(&mut self) {
        self.hide_crosshair = false;
        if self.sm_trigger("shoot") {
            return;
        }
        self.state = GunAnimState::Shoot;
        if let Some((name, mut anim)) = self.find_clip(&["shoot", "shoot_auto"]) {
            // Gunpacks like aa12.animation.json mark `shoot` as `loop: true`,
            // but TaCZ always plays `shoot` as PLAY_ONCE_STOP.
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.025);
        }
    }

    pub fn trigger_reload(&mut self, is_empty: bool) {
        self.hide_crosshair = false;
        if self.sm_trigger("reload") {
            self.state = if is_empty { GunAnimState::ReloadEmpty } else { GunAnimState::ReloadTactical };
            return;
        }
        self.state = if is_empty {
            GunAnimState::ReloadEmpty
        } else {
            GunAnimState::ReloadTactical
        };
        let candidates = if is_empty {
            &["reload_empty", "reload"][..]
        } else {
            &["reload_tactical", "reload"][..]
        };
        if let Some((name, mut anim)) = self.find_clip(candidates) {
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.10);
        }
    }

    pub fn trigger_inspect(&mut self, is_empty: bool) {
        if !self.env.aiming && self.env.aim_progress <= 0.005 {
            self.env.aim_progress = 0.0;
        }
        if let Some(sm) = self.sm.0.as_mut() {
            sm.set_env(&self.env);
        }
        if self.sm_trigger("inspect") {
            self.state = if is_empty { GunAnimState::InspectEmpty } else { GunAnimState::Inspect };
            return;
        }
        self.state = if is_empty {
            GunAnimState::InspectEmpty
        } else {
            GunAnimState::Inspect
        };
        let candidates = if is_empty {
            &["inspect_empty", "inspect"][..]
        } else {
            &["inspect"][..]
        };
        if let Some((name, mut anim)) = self.find_clip(candidates) {
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.10);
        }
    }

    pub fn trigger_bolt(&mut self) {
        self.hide_crosshair = false;
        if self.sm_trigger("bolt") {
            return;
        }
        self.state = GunAnimState::Bolt;
        if let Some((name, mut anim)) = self.find_clip(&["bolt"]) {
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.08);
        }
    }

    pub fn trigger_melee(&mut self) {
        self.hide_crosshair = false;
        let input = if self.melee_uses_stock { "bayonet_stock" } else { "bayonet_push" };
        if self.sm_trigger(input) {
            return;
        }
        self.state = GunAnimState::Melee;
        if let Some((name, mut anim)) =
            self.find_clip(&["melee_stock", "melee_push", "melee_bayonet", "melee"])
        {
            anim.loop_mode = AnimLoopMode::Once;
            self.runner.play(name, anim, 0.08);
        }
    }

    /// Advances the animation runner and returns any sound effect keys triggered on this step.
    pub fn tick(&mut self, dt_s: f32) -> Vec<String> {
        if let Some(sm) = self.sm.0.as_mut() {
            sm.set_env(&self.env);
            match sm.update(dt_s) {
                Ok(out) => {
                    self.tracks = out.tracks;
                    self.refresh_active_compiled();
                    self.shell_events.extend(out.shells);
                    self.hide_crosshair = out.hide_crosshair;
                    self.sm_derive_state();
                    return self.sm_collect_sounds();
                }
                Err(e) => {
                    log::warn!("[tacz] state machine update failed: {e}");
                    self.sm = SmSlot(None);
                }
            }
        }
        if let Some(base) = self.runner.base.as_mut() {
            let _ = base.advance(dt_s);
        }
        let sounds = self.runner.advance(dt_s);
        if self.state == GunAnimState::PutAway
            && let Some(limit) = self.put_away_limit_s
            && self.runner.elapsed_s >= limit
        {
            self.runner.finished = true;
        }
        if !matches!(self.state, GunAnimState::Idle | GunAnimState::PutAway) && self.runner.finished
        {
            self.play_idle();
        }
        sounds
    }

    pub fn sample_bone(&self, bone_name: &str) -> BoneTransform {
        if self.sm.0.is_some() {
            return self.sm_sample_bone(bone_name);
        }
        self.runner.sample_bone(bone_name)
    }

    /// Returns `true` if any currently active animation track defines keyframes for `bone_name`.
    pub fn has_bone_anim(&self, bone_name: &str) -> bool {
        if self.sm.0.is_some() {
            return self
                .tracks
                .iter()
                .any(|t| self.clip(&t.name).is_some_and(|c| c.bones.contains_key(bone_name)));
        }
        self.runner
            .current
            .as_ref()
            .is_some_and(|c| c.bones.contains_key(bone_name))
    }

    /// Samples only the non-blending (main) pose vs blending (walk/idle/shoot) pose separately
    /// for `root` so ADS constraint dampening can stabilize idle/walk bobbing without disturbing
    /// reload, draw, or inspect poses.
    pub fn sample_bone_with_ads_constraint(&self, bone_name: &str, ads: f32) -> BoneTransform {
        if self.sm.0.is_none() || !bone_name.eq_ignore_ascii_case("root") || ads <= 0.001 {
            return self.sample_bone(bone_name);
        }
        self.sm_sample_bone_with_ads(bone_name, Some(ads))
    }

    /// Precompiled bone-index fast path used by `first_person::render_first_person_gun`.
    pub fn sample_bone_idx_with_ads_constraint(
        &self,
        bone_idx: usize,
        bone_name: &str,
        ads: f32,
    ) -> BoneTransform {
        if self.sm.0.is_none() {
            return self.runner.sample_bone(bone_name);
        }
        let dampen = (self.bound_root_idx == Some(bone_idx) && ads > 0.001).then_some(ads);
        self.sm_sample_bone_with_ads_generic(Some(bone_idx), bone_name, dampen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_render::animation::parse_bedrock_animations;

    #[test]
    fn transitions_from_draw_to_idle_when_finished() {
        let anims = parse_bedrock_animations(
            r#"{
                "format_version": "1.8.0",
                "animations": {
                    "static_idle": { "loop": true, "bones": {} },
                    "draw": { "animation_length": 0.4, "bones": {} }
                }
            }"#,
        )
        .unwrap();

        let mut fsm = GunAnimationStateContext::default();
        fsm.set_clips(anims, None);
        assert_eq!(fsm.state, GunAnimState::Idle);

        fsm.trigger_draw();
        assert_eq!(fsm.state, GunAnimState::Draw);

        fsm.tick(0.5);
        assert_eq!(fsm.state, GunAnimState::Idle);
    }

    #[test]
    fn auto_shoot_restarts_and_reload_distinguishes_empty_vs_tactical() {
        let anims = parse_bedrock_animations(
            r#"{
                "format_version": "1.8.0",
                "animations": {
                    "static_idle": { "loop": true, "bones": {} },
                    "shoot": { "animation_length": 0.5, "bones": {} },
                    "reload_empty": { "animation_length": 2.5, "bones": {} },
                    "reload_tactical": { "animation_length": 1.8, "bones": {} }
                }
            }"#,
        )
        .unwrap();

        let mut fsm = GunAnimationStateContext::default();
        fsm.set_clips(anims, None);

        fsm.trigger_shoot();
        fsm.tick(0.1);
        assert!(fsm.runner.elapsed_s > 0.05);
        fsm.trigger_shoot();
        assert_eq!(fsm.state, GunAnimState::Shoot);
        assert!(fsm.runner.elapsed_s < 1e-5);

        fsm.trigger_reload(false);
        assert_eq!(fsm.state, GunAnimState::ReloadTactical);
        assert_eq!(fsm.runner.current_name, "reload_tactical");
        assert!(fsm.is_reloading());

        fsm.trigger_reload(true);
        assert_eq!(fsm.state, GunAnimState::ReloadEmpty);
        assert_eq!(fsm.runner.current_name, "reload_empty");
        assert!(fsm.is_reloading());
    }

    #[test]
    fn put_away_plays_once_and_holds_finished_state() {
        let anims = parse_bedrock_animations(
            r#"{
                "format_version": "1.8.0",
                "animations": {
                    "static_idle": { "loop": true, "bones": {} },
                    "put_away": { "animation_length": 0.4, "bones": {} }
                }
            }"#,
        )
        .unwrap();
        let mut fsm = GunAnimationStateContext::default();
        fsm.set_clips(anims, None);
        assert!(fsm.trigger_put_away());
        assert_eq!(fsm.state, GunAnimState::PutAway);
        fsm.tick(0.5);
        assert_eq!(fsm.state, GunAnimState::PutAway);
        assert!(fsm.runner.finished);
    }

    #[test]
    fn higher_track_with_rotation_only_preserves_base_track_position_and_scale() {
        let anims = parse_bedrock_animations(
            r#"{
                "format_version": "1.8.0",
                "animations": {
                    "static_idle": {
                        "loop": true,
                        "bones": {
                            "slide": {
                                "position": [1, 2, 3],
                                "rotation": [0, 10, 0],
                                "scale": [0.5, 0.75, 1.25]
                            }
                        }
                    },
                    "rot_only": {
                        "animation_length": 0.5,
                        "bones": {
                            "slide": {
                                "rotation": [0, 50, 0]
                            }
                        }
                    },
                    "pos_prev": {
                        "animation_length": 0.5,
                        "bones": {
                            "slide": {
                                "position": [11, 2, 3],
                                "rotation": [0, 10, 0]
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut fsm = GunAnimationStateContext::default();
        fsm.set_clips(anims, None);
        fsm.tracks = vec![
            TrackOut {
                line: 0,
                idx: 0,
                name: "static_idle".to_owned(),
                blending: false,
                ..Default::default()
            },
            TrackOut {
                line: 1,
                idx: 0,
                name: "rot_only".to_owned(),
                blending: false,
                ..Default::default()
            },
        ];

        let tf = fsm.sm_sample_bone("slide");
        assert_eq!(tf.position, [1.0, 2.0, 3.0]);
        assert_eq!(tf.scale, [0.5, 0.75, 1.25]);
        assert_eq!(tf.rotation, [0.0, 50.0, 0.0]);

        // Cross-fade from `pos_prev` (position=[11,2,3], rotation=[0,10,0]) to `rot_only`
        // (no position, rotation=[0,50,0]) at half duration uses ease_out_quartic(0.5)=0.9375:
        // position blends smoothly back toward BASE_TRACK [1,2,3], scale stays [0.5,0.75,1.25].
        fsm.tracks[1].prev_name = "pos_prev".to_owned();
        fsm.tracks[1].trans_dur = 0.2;
        fsm.tracks[1].trans_t = 0.1;
        let mid = fsm.sm_sample_bone("slide");
        let a = ease_out_quartic(0.5);
        assert!((mid.position[0] - (11.0 + (1.0 - 11.0) * a)).abs() < 1e-4);
        assert!((mid.rotation[1] - (10.0 + (50.0 - 10.0) * a)).abs() < 1e-3);
        assert_eq!(mid.scale, [0.5, 0.75, 1.25]);
    }

    #[test]
    fn reload_anim_speed_scale_syncs_clip_with_gameplay_timer() {
        assert!((reload_anim_speed_scale(2.0, 2.0) - 1.0).abs() < 1e-6);
        assert!((reload_anim_speed_scale(3.0, 2.0) - 1.5).abs() < 1e-6);
        // Clamps extremes safely.
        assert_eq!(reload_anim_speed_scale(10.0, 1.0), 2.5);
        assert_eq!(reload_anim_speed_scale(0.5, 5.0), 0.5);
        assert_eq!(reload_anim_speed_scale(0.0, 2.0), 1.0);
    }
}

/// Computes the playback speed multiplier so a reload animation clip of length `clip_len_s`
/// aligns with the authoritative gameplay reload timer (`target_s` from `reload_bolt.rs`).
pub fn reload_anim_speed_scale(clip_len_s: f32, target_s: f32) -> f32 {
    if clip_len_s <= 0.01 || target_s <= 0.01 || !clip_len_s.is_finite() || !target_s.is_finite() {
        return 1.0;
    }
    (clip_len_s / target_s).clamp(0.5, 2.5)
}
