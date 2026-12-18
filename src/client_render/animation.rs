//! Bedrock `.animation.json` parser and `ObjectAnimationRunner` with
//! `linear`, `catmullrom`, and `step` interpolation, `easeOutCubic` pose-snapshot
//! cross-fade blending, and sound keyframes.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::gunpack::jsonc::from_jsonc_str;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimLoopMode {
    Once,
    Loop,
    HoldOnLastFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeLerpMode {
    Linear,
    CatmullRom,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimKeyframe {
    pub time_s: f32,
    pub pre: [f32; 3],
    pub post: [f32; 3],
    pub lerp_mode: KeyframeLerpMode,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AnimChannel {
    Static([f32; 3]),
    Keyframes(Vec<AnimKeyframe>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneTimeline {
    pub position: Option<AnimChannel>,
    pub rotation: Option<AnimChannel>,
    pub scale: Option<AnimChannel>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneTransform {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BedrockAnimation {
    pub loop_mode: AnimLoopMode,
    pub animation_length: f32,
    pub bones: HashMap<String, BoneTimeline>,
    pub sound_effects: Vec<(f32, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BedrockAnimationFile {
    pub animations: HashMap<String, BedrockAnimation>,
}

fn parse_vec3(v: &Value) -> Option<[f32; 3]> {
    if let Some(s) = v.as_f64() {
        let f = s as f32;
        return Some([f, f, f]);
    }
    let arr = v.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([
        arr[0].as_f64().unwrap_or(0.0) as f32,
        arr[1].as_f64().unwrap_or(0.0) as f32,
        arr[2].as_f64().unwrap_or(0.0) as f32,
    ])
}

fn parse_lerp_mode(kf_obj: &serde_json::Map<String, Value>) -> KeyframeLerpMode {
    match kf_obj.get("lerp_mode").and_then(|m| m.as_str()) {
        Some("catmullrom") => KeyframeLerpMode::CatmullRom,
        Some("step") => KeyframeLerpMode::Step,
        _ => KeyframeLerpMode::Linear,
    }
}

fn parse_channel(v: &Value) -> Option<AnimChannel> {
    if let Some(vec3) = parse_vec3(v) {
        return Some(AnimChannel::Static(vec3));
    }
    let obj = v.as_object()?;
    let mut frames = Vec::new();
    for (time_str, val) in obj {
        let Ok(time_s) = time_str.parse::<f32>() else {
            continue;
        };
        if let Some(vec3) = parse_vec3(val) {
            frames.push(AnimKeyframe {
                time_s,
                pre: vec3,
                post: vec3,
                lerp_mode: KeyframeLerpMode::Linear,
            });
        } else if let Some(kf_obj) = val.as_object() {
            let post = kf_obj
                .get("post")
                .and_then(parse_vec3)
                .unwrap_or([0.0; 3]);
            let pre = kf_obj.get("pre").and_then(parse_vec3).unwrap_or(post);
            let lerp_mode = parse_lerp_mode(kf_obj);
            frames.push(AnimKeyframe {
                time_s,
                pre,
                post,
                lerp_mode,
            });
        }
    }
    frames.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    Some(AnimChannel::Keyframes(frames))
}

/// Parses a Bedrock `.animation.json` file.
pub fn parse_bedrock_animations(json_text: &str) -> Result<BedrockAnimationFile, String> {
    let root: Value = from_jsonc_str(json_text).map_err(|e| format!("anim json: {e}"))?;
    let mut animations = HashMap::new();
    let Some(anims_obj) = root.get("animations").and_then(|v| v.as_object()) else {
        return Ok(BedrockAnimationFile { animations });
    };

    for (name, anim_val) in anims_obj {
        let loop_mode = match anim_val.get("loop") {
            Some(Value::Bool(true)) => AnimLoopMode::Loop,
            Some(Value::String(s)) if s == "hold_on_last_frame" => AnimLoopMode::HoldOnLastFrame,
            _ => AnimLoopMode::Once,
        };
        let mut max_time = anim_val
            .get("animation_length")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32;

        let mut bones = HashMap::new();
        if let Some(bones_obj) = anim_val.get("bones").and_then(|v| v.as_object()) {
            for (bone_name, bone_val) in bones_obj {
                let position = bone_val.get("position").and_then(parse_channel);
                let rotation = bone_val.get("rotation").and_then(parse_channel);
                let scale = bone_val.get("scale").and_then(parse_channel);
                for ch in [&position, &rotation, &scale].into_iter().flatten() {
                    if let AnimChannel::Keyframes(kfs) = ch
                        && let Some(last) = kfs.last()
                    {
                        max_time = max_time.max(last.time_s);
                    }
                }
                bones.insert(
                    bone_name.clone(),
                    BoneTimeline {
                        position,
                        rotation,
                        scale,
                    },
                );
            }
        }

        let mut sound_effects = Vec::new();
        if let Some(se_obj) = anim_val.get("sound_effects").and_then(|v| v.as_object()) {
            for (time_str, val) in se_obj {
                if let Ok(t) = time_str.parse::<f32>()
                    && let Some(effect) = val.get("effect").and_then(|e| e.as_str())
                {
                    sound_effects.push((t, effect.to_owned()));
                }
            }
            sound_effects.sort_by(|a, b| a.0.total_cmp(&b.0));
        }

        animations.insert(
            name.clone(),
            BedrockAnimation {
                loop_mode,
                animation_length: max_time.max(0.01),
                bones,
                sound_effects,
            },
        );
    }

    Ok(BedrockAnimationFile { animations })
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

pub(crate) fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn catmull_rom3(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32) -> [f32; 3] {
    let t2 = t * t;
    let t3 = t2 * t;
    let mut out = [0.0; 3];
    for i in 0..3 {
        out[i] = 0.5
            * ((2.0 * p1[i])
                + (-p0[i] + p2[i]) * t
                + (2.0 * p0[i] - 5.0 * p1[i] + 4.0 * p2[i] - p3[i]) * t2
                + (-p0[i] + 3.0 * p1[i] - 3.0 * p2[i] + p3[i]) * t3);
    }
    out
}

fn sample_channel(ch: &AnimChannel, time_s: f32) -> [f32; 3] {
    match ch {
        AnimChannel::Static(v) => *v,
        AnimChannel::Keyframes(kfs) => {
            if kfs.is_empty() {
                return [0.0; 3];
            }
            if time_s <= kfs[0].time_s || kfs.len() == 1 {
                return kfs[0].post;
            }
            let last = kfs.len() - 1;
            if time_s >= kfs[last].time_s {
                return kfs[last].pre;
            }
            let idx = kfs.partition_point(|k| k.time_s <= time_s).saturating_sub(1);
            let k1 = &kfs[idx];
            let k2 = &kfs[(idx + 1).min(last)];
            if k1.lerp_mode == KeyframeLerpMode::Step {
                return k1.post;
            }
            let dt = (k2.time_s - k1.time_s).max(1e-6);
            let alpha = ((time_s - k1.time_s) / dt).clamp(0.0, 1.0);
            if k1.lerp_mode == KeyframeLerpMode::CatmullRom
                || k2.lerp_mode == KeyframeLerpMode::CatmullRom
            {
                let k0 = &kfs[idx.saturating_sub(1)];
                let k3 = &kfs[(idx + 2).min(last)];
                catmull_rom3(k0.post, k1.post, k2.pre, k3.pre, alpha)
            } else {
                lerp3(k1.post, k2.pre, alpha)
            }
        }
    }
}

pub(crate) fn sample_anim_bone(anim: &BedrockAnimation, bone_name: &str, time_s: f32) -> BoneTransform {
    let Some(tl) = anim.bones.get(bone_name) else {
        return BoneTransform::default();
    };
    BoneTransform {
        position: tl
            .position
            .as_ref()
            .map(|c| sample_channel(c, time_s))
            .unwrap_or([0.0; 3]),
        rotation: tl
            .rotation
            .as_ref()
            .map(|c| sample_channel(c, time_s))
            .unwrap_or([0.0; 3]),
        scale: tl
            .scale
            .as_ref()
            .map(|c| sample_channel(c, time_s))
            .unwrap_or([1.0, 1.0, 1.0]),
    }
}

/// Plays a [`BedrockAnimation`] with `easeOutCubic` pose-snapshot cross-fade blending and sound keyframes.
#[derive(Clone, Debug, Default)]
pub struct ObjectAnimationRunner {
    pub current_name: String,
    pub current: Option<BedrockAnimation>,
    pub elapsed_s: f32,
    pub finished: bool,
    prev_pose: HashMap<String, BoneTransform>,
    pub transition_elapsed_s: f32,
    pub transition_duration_s: f32,
    last_sound_check_s: f32,
    /// Idle layer under the playing clip: bones the clip does not animate fall back to it.
    pub base: Option<Box<ObjectAnimationRunner>>,
}

impl ObjectAnimationRunner {
    /// Starts playing `anim` with an `easeOutCubic` cross-fade from the current blended pose.
    pub fn play(&mut self, name: impl Into<String>, anim: BedrockAnimation, transition_s: f32) {
        let dur = transition_s.max(0.0);
        if self.current.is_some() && dur > 0.0 {
            let mut bone_names: HashSet<String> = self.prev_pose.keys().cloned().collect();
            if let Some(cur) = &self.current {
                bone_names.extend(cur.bones.keys().cloned());
            }
            bone_names.extend(anim.bones.keys().cloned());

            let mut snapshot = HashMap::with_capacity(bone_names.len());
            for bone_name in bone_names {
                snapshot.insert(bone_name.clone(), self.sample_bone(&bone_name));
            }
            self.prev_pose = snapshot;
        } else {
            self.prev_pose.clear();
        }

        self.current_name = name.into();
        self.current = Some(anim);
        self.elapsed_s = 0.0;
        self.finished = false;
        self.transition_elapsed_s = 0.0;
        self.transition_duration_s = dur;
        self.last_sound_check_s = -1e-4;
    }

    /// Advances playback by `dt_s` and returns any sound effect keys crossed during this step.
    pub fn advance(&mut self, dt_s: f32) -> Vec<String> {
        let mut sounds = Vec::new();
        let Some(anim) = &self.current else {
            return sounds;
        };
        if self.transition_duration_s > 0.0 {
            self.transition_elapsed_s =
                (self.transition_elapsed_s + dt_s.max(0.0)).min(self.transition_duration_s);
            if self.transition_elapsed_s >= self.transition_duration_s {
                self.prev_pose.clear();
            }
        }
        let prev_t = self.last_sound_check_s;
        self.elapsed_s += dt_s.max(0.0);

        for (t, effect) in &anim.sound_effects {
            if *t > prev_t && *t <= self.elapsed_s {
                sounds.push(effect.clone());
            }
        }
        self.last_sound_check_s = self.elapsed_s;

        if self.elapsed_s >= anim.animation_length {
            match anim.loop_mode {
                AnimLoopMode::Loop => {
                    self.elapsed_s %= anim.animation_length.max(0.01);
                    self.last_sound_check_s = -1e-4;
                }
                AnimLoopMode::HoldOnLastFrame | AnimLoopMode::Once => {
                    self.elapsed_s = anim.animation_length;
                    self.finished = true;
                }
            }
        }
        sounds
    }

    /// Samples the blended transform for `bone_name`.
    pub fn sample_bone(&self, bone_name: &str) -> BoneTransform {
        let Some(cur) = &self.current else {
            return BoneTransform::default();
        };
        let cur_tf = match &self.base {
            Some(base) if !cur.bones.contains_key(bone_name) => base.sample_bone(bone_name),
            _ => sample_anim_bone(cur, bone_name, self.elapsed_s),
        };
        if !self.prev_pose.is_empty()
            && self.transition_duration_s > 0.0
            && self.transition_elapsed_s < self.transition_duration_s
        {
            let alpha = ease_out_cubic(self.transition_elapsed_s / self.transition_duration_s);
            let prev_tf = self.prev_pose.get(bone_name).copied().unwrap_or_default();
            return BoneTransform {
                position: lerp3(prev_tf.position, cur_tf.position, alpha),
                rotation: lerp3(prev_tf.rotation, cur_tf.rotation, alpha),
                scale: lerp3(prev_tf.scale, cur_tf.scale, alpha),
            };
        }
        cur_tf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_keyframes_and_triggers_sound_effects() {
        let src = r#"{
            "format_version": "1.8.0",
            "animations": {
                "reload_empty": {
                    "animation_length": 1.0,
                    "bones": {
                        "magazine": {
                            "position": {
                                "0.0": [0, 0, 0],
                                "0.5": [0, -10, 0],
                                "1.0": [0, 0, 0]
                            }
                        }
                    },
                    "sound_effects": {
                        "0.25": { "effect": "tacz:ak47/ak47_reload_empty_magout" }
                    }
                }
            }
        }"#;
        let file = parse_bedrock_animations(src).expect("parse anims");
        let anim = file.animations.get("reload_empty").unwrap().clone();
        let mut runner = ObjectAnimationRunner::default();
        runner.play("reload_empty", anim, 0.0);

        let s1 = runner.advance(0.25);
        assert_eq!(s1, vec!["tacz:ak47/ak47_reload_empty_magout"]);
        let tf = runner.sample_bone("magazine");
        assert!((tf.position[1] - (-5.0)).abs() < 1e-4);

        let s2 = runner.advance(0.8);
        assert!(s2.is_empty());
        assert!(runner.finished);
    }

    #[test]
    fn supports_step_catmullrom_scalar_scale_and_smooth_crossfade() {
        let src = r#"{
            "format_version": "1.8.0",
            "animations": {
                "clip_a": {
                    "animation_length": 1.0,
                    "bones": {
                        "bolt": {
                            "position": {
                                "0.0": { "post": [0, 0, 10], "lerp_mode": "step" },
                                "0.5": { "post": [0, 0, 20], "lerp_mode": "linear" }
                            },
                            "scale": 0.5
                        }
                    }
                },
                "clip_b": {
                    "animation_length": 1.0,
                    "bones": {
                        "bolt": {
                            "position": {
                                "0.0": { "post": [0, 0, 0], "lerp_mode": "catmullrom" },
                                "0.5": { "post": [0, 0, 4], "lerp_mode": "catmullrom" },
                                "1.0": { "post": [0, 0, 8], "lerp_mode": "catmullrom" }
                            }
                        }
                    }
                }
            }
        }"#;
        let file = parse_bedrock_animations(src).unwrap();
        let clip_a = file.animations.get("clip_a").unwrap().clone();
        let clip_b = file.animations.get("clip_b").unwrap().clone();

        let mut runner = ObjectAnimationRunner::default();
        runner.play("clip_a", clip_a, 0.0);
        runner.advance(0.25);
        let tf_step = runner.sample_bone("bolt");
        // Step keeps 10.0 until 0.5
        assert!((tf_step.position[2] - 10.0).abs() < 1e-4);
        // Scalar scale shorthand -> [0.5, 0.5, 0.5]
        assert!((tf_step.scale[0] - 0.5).abs() < 1e-4);

        // Cross-fade over 0.1s into clip_b: at t=0.0, pose should not teleport to 0.0
        runner.play("clip_b", clip_b.clone(), 0.1);
        let tf_start = runner.sample_bone("bolt");
        assert!((tf_start.position[2] - 10.0).abs() < 1e-4);

        runner.advance(0.05);
        let tf_mid = runner.sample_bone("bolt");
        assert!(tf_mid.position[2] > 0.4 && tf_mid.position[2] < 10.0);

        // Interrupting mid-blend preserves the current blended pose without snapping
        runner.play("clip_b", clip_b, 0.1);
        let tf_reblend = runner.sample_bone("bolt");
        assert!((tf_reblend.position[2] - tf_mid.position[2]).abs() < 1e-4);
    }
}
