//! Host for TaCZ's Lua animation state machines (`assets/<ns>/scripts/*_state_machine.lua`).
//!
//! The gunpack scripts run unchanged on `piccolo`: `prelude.rs` provides the
//! `context` object (`AnimationStateContext`), track lines (`AnimationController`) and the state
//! driver (`LuaAnimationStateMachine`). Rust feeds per-frame inputs, advances the machine and reads
//! back which clip each track is playing, at which time and how it is blended.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use piccolo::{Callback, CallbackReturn, Closure, Executor, Table, Value};

use crate::gunpack::lua_sandbox::{LuaSandbox, run_with_fuel};
use crate::gunpack::{GunPackError, ResourceId, TACZ_NAMESPACE};

mod prelude;
use prelude::PRELUDE;
const FUEL: i32 = 400_000;

/// One playing track as reported by the Lua machine after an update.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackOut {
    pub line: i64,
    pub idx: i64,
    /// Increments every time a new clip starts on the track.
    pub serial: i64,
    pub name: String,
    pub time: f32,
    pub length: f32,
    pub blending: bool,
    pub looping: bool,
    pub trans_t: f32,
    pub trans_dur: f32,
    pub prev_name: String,
    pub prev_time: f32,
}

#[derive(Default)]
struct Shared {
    lengths: HashMap<String, f32>,
    tracks: Vec<TrackOut>,
    shells: Vec<i64>,
    hide_crosshair: bool,
}

/// Inputs the scripts query through `context:*` (pushed every frame).
#[derive(Clone, Debug, Default)]
pub struct SmEnv {
    pub fire_mode: i64,
    pub ammo: i64,
    pub max_ammo: i64,
    pub bullet_in_barrel: bool,
    pub has_ammo_to_consume: bool,
    pub mag_ext: i64,
    pub crawl: bool,
    pub aiming: bool,
    pub aim_progress: f64,
    pub put_away_time: f64,
    pub now_ms: f64,
    pub last_shoot_ms: f64,
    pub shoot_interval_ms: f64,
    pub shoot_cooldown_ms: f64,
    pub on_ground: bool,
    pub input_up: bool,
    pub input_down: bool,
    pub input_left: bool,
    pub input_right: bool,
    pub walk_dist: f64,
    pub slide: bool,
    pub charging: bool,
    pub over_heat: bool,
    pub reload_state: i64,
    pub attachments: Vec<(String, String)>,
}

/// Result of one [`AnimSm::update`].
#[derive(Clone, Debug, Default)]
pub struct SmOutput {
    pub tracks: Vec<TrackOut>,
    /// Indices passed to `context:popShellFrom`.
    pub shells: Vec<i64>,
    pub hide_crosshair: bool,
}

/// A running Lua animation state machine.
pub struct AnimSm {
    sandbox: LuaSandbox,
    shared: Arc<Mutex<Shared>>,
    /// Attachments already handed to the script: the Lua table is rebuilt only when they change.
    sent_attachments: Option<Vec<(String, String)>>,
}

// SAFETY: the `piccolo` VM (gc-arena with `Rc`/raw GC pointers) is `!Send` only because those
// pointers must not be touched from two threads at once. An `AnimSm` owns its whole arena and every
// access goes through `ClientRenderState`'s `Mutex`, so the VM is only ever used by one thread at a
// time and nothing inside it is shared with other threads (the callbacks hold `Arc<Mutex<_>>` only).
unsafe impl Send for AnimSm {}

fn script_key(ns: &str, path: &str) -> Option<ResourceId> {
    // `require("{namespace}_{path}")` resolves to namespace `tacz`, path `{namespace}_{path}`.
    ResourceId::new(TACZ_NAMESPACE, format!("{ns}_{path}")).ok()
}

/// Maps `scripts/*.lua` of every namespace to the keys `require` uses.
pub fn script_map(raw: &BTreeMap<ResourceId, String>) -> BTreeMap<ResourceId, String> {
    let mut out = BTreeMap::new();
    for (id, src) in raw {
        if let Some(k) = script_key(id.namespace(), id.path()) {
            out.insert(k, src.clone());
        }
    }
    out
}

fn err<'gc>(ctx: piccolo::Context<'gc>, msg: &str) -> piccolo::Error<'gc> {
    piccolo::Error::from_value(Value::String(piccolo::String::from_slice(&ctx, msg.as_bytes())))
}

fn json_to_lua<'gc>(ctx: piccolo::Context<'gc>, v: &serde_json::Value) -> Value<'gc> {
    match v {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Boolean(*b),
        serde_json::Value::Number(n) => Value::Number(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => Value::String(ctx.intern(s.as_bytes())),
        serde_json::Value::Array(a) => {
            let t = Table::new(&ctx);
            for (i, x) in a.iter().enumerate() {
                let _ = t.set(ctx, (i + 1) as i64, json_to_lua(ctx, x));
            }
            Value::Table(t)
        }
        serde_json::Value::Object(o) => {
            let t = Table::new(&ctx);
            for (k, x) in o {
                let _ = t.set(ctx, ctx.intern(k.as_bytes()), json_to_lua(ctx, x));
            }
            Value::Table(t)
        }
    }
}

fn set_field<'gc>(ctx: piccolo::Context<'gc>, t: Table<'gc>, k: &str, v: Value<'gc>) {
    let _ = t.set(ctx, ctx.intern(k.as_bytes()), v);
}

fn exec_chunk(sandbox: &mut LuaSandbox, name: &str, code: &str) -> Result<(), String> {
    let lua = sandbox.lua_mut();
    let exec = lua
        .try_enter(|ctx| {
            let closure = Closure::load(ctx, Some(name), code.as_bytes())?;
            Ok(ctx.stash(Executor::start(ctx, closure.into(), ())))
        })
        .map_err(|e| format!("{name}: {e}"))?;
    run_with_fuel(lua, &exec, FUEL).map_err(|e| format!("{name}: {e}"))
}

impl AnimSm {
    /// Loads the entry script (`state_machine`, e.g. `tacz:default_state_machine_v2`) and starts it.
    ///
    /// `scripts` are the raw `assets/*/scripts/*.lua` sources, `clip_lengths` maps every clip name the
    /// gun can play (own animation file plus the default fallback) to its length in seconds.
    pub fn new(
        scripts: &BTreeMap<ResourceId, String>,
        entry: &ResourceId,
        clip_lengths: HashMap<String, f32>,
        params: &serde_json::Value,
        env: &SmEnv,
    ) -> Result<Self, GunPackError> {
        let mut sandbox = LuaSandbox::new(script_map(scripts))?;
        let shared = Arc::new(Mutex::new(Shared {
            lengths: clip_lengths,
            ..Default::default()
        }));
        let to_err = |e: String| GunPackError::LuaError(e);

        let sh = Arc::clone(&shared);
        let params = params.clone();
        sandbox
            .lua_mut()
            .try_enter(|ctx| {
                let sh_len = Arc::clone(&sh);
                ctx.set_global(
                    "__anim_length",
                    Callback::from_fn(&ctx, move |ctx, _e, mut stack| {
                        let name = match stack.get(0) {
                            Value::String(s) => s.to_str().unwrap_or("").to_owned(),
                            _ => String::new(),
                        };
                        stack.clear();
                        if let Some(l) = sh_len.lock().unwrap().lengths.get(&name) {
                            stack.push_back(Value::Number(*l as f64));
                        }
                        let _ = ctx;
                        Ok(CallbackReturn::Return)
                    }),
                )?;
                let sh_track = Arc::clone(&sh);
                ctx.set_global(
                    "__emit_track",
                    Callback::from_fn(&ctx, move |_ctx, _e, mut stack| {
                        let num = |i: usize| stack.get(i).to_number().unwrap_or(0.0);
                        let int = |i: usize| stack.get(i).to_integer().unwrap_or(0);
                        let boolean = |i: usize| !matches!(stack.get(i), Value::Nil | Value::Boolean(false));
                        let text = |i: usize| match stack.get(i) {
                            Value::String(s) => s.to_str().unwrap_or("").to_owned(),
                            _ => String::new(),
                        };
                        let t = TrackOut {
                            line: int(0),
                            idx: int(1),
                            serial: int(2),
                            name: text(3),
                            time: num(4) as f32,
                            length: num(5) as f32,
                            blending: boolean(6),
                            looping: boolean(7),
                            trans_t: num(8) as f32,
                            trans_dur: num(9) as f32,
                            prev_name: text(10),
                            prev_time: num(11) as f32,
                        };
                        sh_track.lock().unwrap().tracks.push(t);
                        stack.clear();
                        Ok(CallbackReturn::Return)
                    }),
                )?;
                let sh_ev = Arc::clone(&sh);
                ctx.set_global(
                    "__emit_event",
                    Callback::from_fn(&ctx, move |_ctx, _e, mut stack| {
                        let kind = match stack.get(0) {
                            Value::String(s) => s.to_str().unwrap_or("").to_owned(),
                            _ => String::new(),
                        };
                        let a = stack.get(1).to_integer().unwrap_or(0);
                        let mut g = sh_ev.lock().unwrap();
                        match kind.as_str() {
                            "shell" => g.shells.push(a),
                            "hide_crosshair" => g.hide_crosshair = a != 0,
                            _ => {}
                        }
                        stack.clear();
                        Ok(CallbackReturn::Return)
                    }),
                )?;
                Ok(())
            })
            .map_err(|e| to_err(format!("anim sm callbacks: {e}")))?;

        exec_chunk(&mut sandbox, "@anim_sm_prelude", PRELUDE).map_err(to_err)?;

        // __env.params = script_param
        sandbox
            .lua_mut()
            .try_enter(|ctx| {
                let env = Table::new(&ctx);
                env.set(ctx, ctx.intern(b"params"), json_to_lua(ctx, &params))?;
                ctx.set_global("__env", env)?;
                Ok(())
            })
            .map_err(|e| to_err(format!("anim sm env: {e}")))?;

        let key = format!("{}_{}", entry.namespace(), entry.path());
        let boot = format!("__sm_load(require(\"{key}\"))");
        let mut sm = Self { sandbox, shared, sent_attachments: None };
        // Scripts pose the gun from their `entry` functions, which already ask for the fire mode
        // and ammo: the inputs have to be there before the load.
        sm.set_env(env);
        exec_chunk(&mut sm.sandbox, "@anim_sm_boot", &boot).map_err(to_err)?;
        Ok(sm)
    }

    fn call_global_f64(&mut self, name: &'static str, arg: f64) -> Result<(), String> {
        let lua = self.sandbox.lua_mut();
        let exec = lua
            .try_enter(|ctx| {
                let Value::Function(f) = ctx.get_global(name) else {
                    return Err(err(ctx, "missing function"));
                };
                Ok(ctx.stash(Executor::start(ctx, f, (arg,))))
            })
            .map_err(|e| format!("{name}: {e}"))?;
        run_with_fuel(lua, &exec, FUEL).map_err(|e| format!("{name}: {e}"))
    }

    fn call_global_str(&mut self, name: &'static str, arg: &str) -> Result<(), String> {
        let lua = self.sandbox.lua_mut();
        let exec = lua
            .try_enter(|ctx| {
                let Value::Function(f) = ctx.get_global(name) else {
                    return Err(err(ctx, "missing function"));
                };
                let s = ctx.intern(arg.as_bytes());
                Ok(ctx.stash(Executor::start(ctx, f, (s,))))
            })
            .map_err(|e| format!("{name}: {e}"))?;
        run_with_fuel(lua, &exec, FUEL).map_err(|e| format!("{name}: {e}"))
    }

    fn call_global_0(&mut self, name: &'static str) -> Result<(), String> {
        let lua = self.sandbox.lua_mut();
        let exec = lua
            .try_enter(|ctx| {
                let Value::Function(f) = ctx.get_global(name) else {
                    return Err(err(ctx, "missing function"));
                };
                Ok(ctx.stash(Executor::start(ctx, f, ())))
            })
            .map_err(|e| format!("{name}: {e}"))?;
        run_with_fuel(lua, &exec, FUEL).map_err(|e| format!("{name}: {e}"))
    }

    /// Feeds an input (`INPUT_*` string) to the state machine.
    pub fn trigger(&mut self, input: &str) -> Result<(), String> {
        self.call_global_str("__sm_trigger", input)
    }

    /// Replaces the per-frame inputs the scripts query.
    pub fn set_env(&mut self, env: &SmEnv) {
        let attachments_changed = self.sent_attachments.as_ref() != Some(&env.attachments);
        if attachments_changed {
            self.sent_attachments = Some(env.attachments.clone());
        }
        let lua = self.sandbox.lua_mut();
        lua.enter(|ctx| {
            let Value::Table(t) = ctx.get_global("__env") else {
                return;
            };
            macro_rules! set {
                ($k:expr, $v:expr) => {
                    set_field(ctx, t, $k, $v)
                };
            }
            set!("fire_mode", Value::Integer(env.fire_mode));
            set!("ammo", Value::Integer(env.ammo));
            set!("max_ammo", Value::Integer(env.max_ammo));
            set!("bullet_in_barrel", Value::Boolean(env.bullet_in_barrel));
            set!("has_ammo_to_consume", Value::Boolean(env.has_ammo_to_consume));
            set!("mag_ext", Value::Integer(env.mag_ext));
            set!("crawl", Value::Boolean(env.crawl));
            set!("aiming", Value::Boolean(env.aiming));
            set!("aim_progress", Value::Number(env.aim_progress));
            set!("put_away_time", Value::Number(env.put_away_time));
            set!("now_ms", Value::Number(env.now_ms));
            set!("last_shoot_ms", Value::Number(env.last_shoot_ms));
            set!("shoot_interval_ms", Value::Number(env.shoot_interval_ms));
            set!("shoot_cooldown_ms", Value::Number(env.shoot_cooldown_ms));
            set!("on_ground", Value::Boolean(env.on_ground));
            set!("input_up", Value::Boolean(env.input_up));
            set!("input_down", Value::Boolean(env.input_down));
            set!("input_left", Value::Boolean(env.input_left));
            set!("input_right", Value::Boolean(env.input_right));
            set!("walk_dist", Value::Number(env.walk_dist));
            set!("slide", Value::Boolean(env.slide));
            set!("charging", Value::Boolean(env.charging));
            set!("over_heat", Value::Boolean(env.over_heat));
            set!("reload_state", Value::Integer(env.reload_state));
            if attachments_changed {
                let att = Table::new(&ctx);
                for (k, v) in &env.attachments {
                    let _ = att.set(ctx, ctx.intern(k.as_bytes()), Value::String(ctx.intern(v.as_bytes())));
                }
                set!("attachments", Value::Table(att));
            }
        });
    }

    /// Advances the machine by `dt` seconds and returns the playing tracks.
    pub fn update(&mut self, dt: f32) -> Result<SmOutput, String> {
        self.call_global_f64("__sm_update", dt as f64)?;
        {
            let mut g = self.shared.lock().unwrap();
            g.tracks.clear();
        }
        self.call_global_0("__sm_snapshot")?;
        let mut g = self.shared.lock().unwrap();
        Ok(SmOutput {
            tracks: std::mem::take(&mut g.tracks),
            shells: std::mem::take(&mut g.shells),
            hide_crosshair: g.hide_crosshair,
        })
    }
}

#[cfg(test)]
mod tests;
