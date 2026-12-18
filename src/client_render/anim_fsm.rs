//! Client-side firearm animation state machine (`GunAnimationStateContext`).

use std::collections::{BTreeMap, HashMap};

use super::anim_sm::{AnimSm, SmEnv, TrackOut};
use super::animation::{
    AnimLoopMode, BedrockAnimation, BedrockAnimationFile, BoneTransform, ObjectAnimationRunner,
    ease_out_cubic, lerp3, sample_anim_bone,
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
        let mut lengths: HashMap<String, f32> = HashMap::new();
        for file in std::iter::once(&self.clips).chain(self.fallback_clips.iter()) {
            for (name, anim) in &file.animations {
                lengths.entry(name.clone()).or_insert(anim.animation_length);
            }
        }
        match AnimSm::new(scripts, entry, lengths, params) {
            Ok(sm) => {
                self.sm = SmSlot(Some(sm));
                self.tracks.clear();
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

    /// Pose of `bone` from the Lua tracks: later non-blending tracks replace earlier ones,
    /// blending tracks (walk, run, shoot kick) are added on top.
    fn sm_sample_bone(&self, bone: &str) -> BoneTransform {
        let mut result = BoneTransform::default();
        let mut add = BoneTransform::default();
        for t in &self.tracks {
            let Some(cur) = self.clip(&t.name) else { continue };
            let has_cur = cur.bones.contains_key(bone);
            let cur_tf = sample_anim_bone(cur, bone, t.time);
            let mut tf = None;
            if t.trans_dur > 0.0 && !t.prev_name.is_empty() {
                let prev = self.clip(&t.prev_name);
                let has_prev = prev.is_some_and(|p| p.bones.contains_key(bone));
                if has_cur || has_prev {
                    let prev_tf = prev
                        .map(|p| sample_anim_bone(p, bone, t.prev_time))
                        .unwrap_or_default();
                    let a = ease_out_cubic(t.trans_t / t.trans_dur);
                    tf = Some(BoneTransform {
                        position: lerp3(prev_tf.position, cur_tf.position, a),
                        rotation: lerp3(prev_tf.rotation, cur_tf.rotation, a),
                        scale: lerp3(prev_tf.scale, cur_tf.scale, a),
                    });
                }
            } else if has_cur {
                tf = Some(cur_tf);
            }
            let Some(tf) = tf else { continue };
            if t.blending {
                for i in 0..3 {
                    add.position[i] += tf.position[i];
                    add.rotation[i] += tf.rotation[i];
                    add.scale[i] *= tf.scale[i];
                }
            } else {
                result = tf;
            }
        }
        for i in 0..3 {
            result.position[i] += add.position[i];
            result.rotation[i] += add.rotation[i];
            result.scale[i] *= add.scale[i];
        }
        result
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
        if self.state != GunAnimState::PutAway || state == GunAnimState::PutAway {
            self.state = state;
        }
        let put_away_done = self
            .tracks
            .iter()
            .any(|t| t.name == "put_away" && t.time >= t.length - 1e-3);
        if self.state == GunAnimState::PutAway {
            self.runner.finished = put_away_done;
        }
    }

    pub fn set_clips(
        &mut self,
        clips: BedrockAnimationFile,
        fallback_clips: Option<BedrockAnimationFile>,
    ) {
        self.clips = clips;
        self.fallback_clips = fallback_clips;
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
        if self.sm.0.is_some() {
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
        if self.sm_trigger("bayonet_stock") {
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
}
