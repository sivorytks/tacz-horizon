//! Lua source of the animation state machine runtime (a `.rs` file so native builds ship it).

pub const PRELUDE: &str = r####"-- Runtime for TaCZ's Lua animation state machines (LuaAnimationStateMachine / AnimationStateContext /
-- AnimationController), written in Lua so the gunpack scripts run unchanged.
-- Rust provides: __env (per-frame inputs), __anim_length(name), __emit_track(...), __emit_event(kind, a).

PLAY_ONCE_HOLD = 0
PLAY_ONCE_STOP = 1
LOOP = 2

-- Fire modes, matching TaCZ `FireMode.java` ordinals (`AUTO=0, SEMI=1, BURST=2, UNKNOWN=3`).
AUTO = 0
SEMI = 1
BURST = 2

INPUT_DRAW = "draw"
INPUT_PUT_AWAY = "put_away"
INPUT_SHOOT = "shoot"
INPUT_RELOAD = "reload"
INPUT_INSPECT = "inspect"
INPUT_BOLT = "bolt"
INPUT_FIRE_SELECT = "fire_select"
INPUT_IDLE = "idle"
INPUT_WALK = "walk"
INPUT_RUN = "run"
INPUT_CANCEL_RELOAD = "cancel_reload"
INPUT_BAYONET_MUZZLE = "bayonet_muzzle"
INPUT_BAYONET_STOCK = "bayonet_stock"
INPUT_BAYONET_PUSH = "bayonet_push"

NOT_RELOADING = 0
TACTICAL_RELOAD_FEEDING = 1
TACTICAL_RELOAD_FINISHING = 2
EMPTY_RELOAD_FEEDING = 3
EMPTY_RELOAD_FINISHING = 4

__env = {}

local sm = { M = nil, states = {}, lines = {}, pending = {}, busy = false, hide_cross = false, cb_id = 0 }
local Ctx = {}
Ctx.__index = Ctx
local ctx = setmetatable({}, Ctx)

local function new_track()
    return { state = "empty", name = "", mode = LOOP, blending = false, time = 0, length = 0,
             trans_dur = 0, trans_t = 0, prev_name = "", prev_time = 0, prev_length = 0,
             prev_mode = LOOP, serial = 0, started_cb = -1 }
end

function Ctx:addTrackLine()
    local idx = #sm.lines
    sm.lines[idx + 1] = {}
    return idx
end
function Ctx:ensureTrackLineSize(n)
    if n == nil then return end
    while #sm.lines < n do sm.lines[#sm.lines + 1] = {} end
end
function Ctx:getTrackLineSize() return #sm.lines end
function Ctx:ensureTracksAmount(line, n)
    if line == nil or n == nil then return end
    local l = sm.lines[line + 1]
    if l == nil then Ctx.ensureTrackLineSize(self, line + 1); l = sm.lines[line + 1] end
    while #l < n do l[#l + 1] = new_track() end
end
function Ctx:getTrack(line, idx)
    if line == nil or idx == nil or line < 0 or idx < 0 then return nil end
    local l = sm.lines[line + 1]
    if l == nil or l[idx + 1] == nil then return nil end
    return l[idx + 1]
end
function Ctx:findIdleTrack(line, interrupt_holding)
    local l = sm.lines[line + 1]
    if l == nil then
        Ctx.ensureTrackLineSize(self, line + 1)
        l = sm.lines[line + 1]
    end
    for i = 1, #l do
        if l[i].state == "empty" or (interrupt_holding and l[i].state == "hold") then
            return l[i]
        end
    end
    return Ctx.assignNewTrack(self, line)
end
function Ctx:assignNewTrack(line)
    local l = sm.lines[line + 1]
    if l == nil then
        Ctx.ensureTrackLineSize(self, line + 1)
        l = sm.lines[line + 1]
    end
    local t = new_track()
    l[#l + 1] = t
    return t
end
function Ctx:getAsSingletonTrack(line) return Ctx.getTrack(self, line, 0) end

function Ctx:hasAnimationPrototype(name) return __anim_length(name) ~= nil end

function Ctx:runAnimation(name, track, blending, play_type, transition)
    local len = __anim_length(name)
    if len == nil or track == nil then return end
    transition = transition or 0
    if track.state ~= "empty" and transition > 0 and track.name ~= "" then
        track.prev_name = track.name
        track.prev_time = track.time
        track.prev_length = track.length
        track.prev_mode = track.mode
        track.trans_dur = transition
    else
        track.prev_name = ""
        track.prev_length = 0
        track.prev_mode = LOOP
        track.trans_dur = 0
    end
    track.trans_t = 0
    track.name = name
    track.length = len
    track.time = 0
    track.mode = play_type
    track.blending = blending and true or false
    track.state = "playing"
    track.serial = track.serial + 1
    track.started_cb = sm.cb_id
end
function Ctx:stopAnimation(track)
    if track == nil then return end
    -- Mirror TaCZ `AnimationStateContext.stopAnimation` -> `ObjectAnimationRunner.stop()` during
    -- `transition()` -> `exitAction()`: stopping sets the outgoing clip stopped while keeping the
    -- active `transitionTo` crossfade alive.
    if track.trans_dur > 0 and track.started_cb == sm.cb_id and track.state ~= "empty" and track.name ~= "" then
        return
    end
    track.state = "empty"
    track.name = ""
    track.prev_name = ""
    track.trans_dur = 0
    track.trans_t = 0
end
function Ctx:holdAnimation(track)
    if track == nil or track.state == "empty" then return end
    track.state = "hold"
end
function Ctx:pauseAnimation(track)
    if track ~= nil and track.state == "playing" then track.state = "paused" end
end
function Ctx:resumeAnimation(track)
    if track ~= nil and track.state == "paused" then track.state = "playing" end
end
function Ctx:isStopped(track) return track == nil or track.state == "empty" or track.state == "stopped_trans" end
function Ctx:isHolding(track) return track ~= nil and track.state == "hold" end
function Ctx:isPause(track) return track ~= nil and track.state == "paused" end
function Ctx:setAnimationProgress(track, progress, normalized)
    if track == nil or track.state == "empty" then return end
    -- Match `AnimationStateContext.java:125-147`: only runs on running/paused tracks, allows < 0
    -- (put_away delay when put_away_time > length), and never un-holds `hold` tracks.
    if track.state ~= "playing" and track.state ~= "paused" then return end
    if normalized then progress = progress * track.length end
    track.time = progress
end
function Ctx:adjustAnimationProgress(track, delta, normalized)
    if track == nil or track.state == "empty" then return end
    -- Match `AnimationStateContext.java:149-171`: only runs on playing tracks, allows < 0, and
    -- never un-holds `hold` tracks.
    if track.state ~= "playing" then return end
    if normalized then delta = delta * track.length end
    track.time = track.time + delta
end

-- state machine driver -------------------------------------------------------------------------
local function process_pending()
    sm.busy = true
    local i = 1
    while i <= #sm.pending and i < 64 do
        local input = sm.pending[i]
        i = i + 1
        for si = 1, #sm.states do
            local s = sm.states[si]
            if s.transition ~= nil then
                sm.cb_id = sm.cb_id + 1
                local ns = s.transition(sm.M, ctx, input)
                if ns ~= nil then
                    if s.exit ~= nil then s.exit(sm.M, ctx) end
                    sm.states[si] = ns
                    if ns.entry ~= nil then ns.entry(sm.M, ctx) end
                end
            end
        end
    end
    sm.pending = {}
    sm.busy = false
end

function Ctx:trigger(input)
    sm.pending[#sm.pending + 1] = input
    if not sm.busy then process_pending() end
end

-- queries (values are pushed by Rust every frame into __env) -------------------------------------
function Ctx:getFireMode() return __env.fire_mode or 0 end
function Ctx:getAmmoCount() return __env.ammo or 0 end
function Ctx:getMaxAmmoCount() return __env.max_ammo or 0 end
function Ctx:hasBulletInBarrel() return __env.bullet_in_barrel and true or false end
function Ctx:hasAmmoToConsume() return __env.has_ammo_to_consume and true or false end
function Ctx:getMagExtentLevel() return __env.mag_ext or 0 end
function Ctx:isCrawl() return __env.crawl and true or false end
function Ctx:isAiming() return __env.aiming and true or false end
function Ctx:getAimingProgress() return __env.aim_progress or 0 end
function Ctx:getPutAwayTime()
    local t = __env.put_away_time
    if t ~= nil and t > 0 then return t end
    return 0.5
end
function Ctx:getCurrentTimestamp() return __env.now_ms or 0 end
function Ctx:getRealSystemTimestamp() return __env.real_now_ms or __env.now_ms or 0 end
function Ctx:getLastShootTimestamp() return __env.last_shoot_ms or 0 end
function Ctx:getShootInterval() return __env.shoot_interval_ms or 0 end
function Ctx:getShootCoolDown() return __env.shoot_cooldown_ms or 0 end
function Ctx:adjustClientShootInterval(v)
    if v ~= nil and v ~= 0 then __emit_event("adjust_shoot_interval", v) end
end
function Ctx:isOnGround() return __env.on_ground ~= false end
function Ctx:isCrouching() return __env.crouching and true or false end
function Ctx:isInputUp() return __env.input_up and true or false end
function Ctx:isInputDown() return __env.input_down and true or false end
function Ctx:isInputLeft() return __env.input_left and true or false end
function Ctx:isInputRight() return __env.input_right and true or false end
function Ctx:isInputJumping() return __env.input_jumping and true or false end
function Ctx:getWalkDist() return (__env.walk_dist or 0) - (sm.walk_anchor or 0) end
function Ctx:anchorWalkDist() sm.walk_anchor = __env.walk_dist or 0 end
function Ctx:shouldSlide() return __env.slide and true or false end
function Ctx:isCharging() return __env.charging and true or false end
function Ctx:getChargeProgress() return __env.charge_progress or 0 end
function Ctx:getMaxCharge() return __env.max_charge or 0 end
function Ctx:getChargeThreshold() return __env.charge_threshold or 0 end
function Ctx:isOverHeat() return __env.over_heat and true or false end
function Ctx:getHeatProgress() return __env.heat_progress or 0 end
local function make_nbt_stub()
    local stub = {}
    local mt = {
        __index = function()
            return function() return nil end
        end
    }
    return setmetatable(stub, mt)
end
function Ctx:getNbtAccessor()
    return make_nbt_stub()
end
function Ctx:getReloadStateType() return __env.reload_state or NOT_RELOADING end
function Ctx:getStateMachineParams() return __env.params or {} end
function Ctx:getAttachment(kind)
    local a = __env.attachments
    if a ~= nil and a[kind] ~= nil then return a[kind] end
    return "tacz:empty"
end
function Ctx:popShellFrom(i) __emit_event("shell", i or 0) end
function Ctx:setShouldHideCrossHair(v) sm.hide_cross = v and true or false end
function Ctx:shouldHideCrossHair() return sm.hide_cross end

-- public entry points used by Rust ----------------------------------------------------------------
function __sm_load(M)
    sm.M = M
    sm.lines = {}
    sm.states = {}
    sm.pending = {}
    sm.walk_anchor = 0
    sm.busy = true
    if M.initialize ~= nil then M:initialize(ctx) end
    local list = M:states()
    for i = 1, #list do sm.states[i] = list[i] end
    for i = 1, #sm.states do
        local s = sm.states[i]
        if s.entry ~= nil then s.entry(sm.M, ctx) end
    end
    sm.busy = false
    process_pending()
end

function __sm_trigger(input)
    ctx:trigger(input)
end

function __sm_update(dt)
    -- Match `AnimationStateMachine.java:28-34`: run `state.update(ctx)` BEFORE `controller.update()`.
    sm.busy = true
    for i = 1, #sm.states do
        local s = sm.states[i]
        if s.update ~= nil then s.update(sm.M, ctx) end
    end
    sm.busy = false
    process_pending()
    -- advance tracks (`AnimationController.update()`)
    for li = 1, #sm.lines do
        local l = sm.lines[li]
        for ti = 1, #l do
            local t = l[ti]
            if t.state == "playing" then
                t.time = t.time + dt
                if t.mode == LOOP then
                    if t.length > 0 and t.time >= t.length then t.time = t.time % t.length end
                elseif t.time >= t.length then
                    if t.mode == PLAY_ONCE_HOLD then
                        t.time = t.length
                        t.state = "hold"
                    elseif t.trans_dur > 0 then
                        -- Keep in-flight crossfade alive until `trans_t >= trans_dur`.
                        t.time = t.length
                        t.state = "stopped_trans"
                    else
                        t.state = "empty"
                        t.name = ""
                        t.prev_name = ""
                        t.trans_dur = 0
                        t.trans_t = 0
                    end
                end
            end
            if t.trans_dur > 0 then
                -- Match `ObjectAnimationRunner.java:98,224`: `this.running = false` during
                -- transition, so outgoing `prev_time` stays frozen at the snapshotted pose.
                t.trans_t = t.trans_t + dt
                if t.trans_t >= t.trans_dur then
                    t.trans_dur = 0
                    t.prev_name = ""
                    t.prev_length = 0
                    t.prev_mode = LOOP
                    if t.state == "stopped_trans" then
                        t.state = "empty"
                        t.name = ""
                    end
                end
            end
        end
    end
end

function __sm_snapshot()
    for li = 1, #sm.lines do
        local l = sm.lines[li]
        for ti = 1, #l do
            local t = l[ti]
            if t.state ~= "empty" and t.name ~= "" then
                __emit_track(li - 1, ti - 1, t.serial, t.name, t.time, t.length, t.blending,
                    t.mode == LOOP, t.trans_t, t.trans_dur, t.prev_name, t.prev_time,
                    t.prev_mode == PLAY_ONCE_STOP)
            end
        end
    end
    __emit_event("hide_crosshair", sm.hide_cross and 1 or 0)
end

function __sm_track_state(line, idx)
    local l = sm.lines[line + 1]
    if l == nil or l[idx + 1] == nil then return "empty" end
    if l[idx + 1].state == "stopped_trans" then return "empty" end
    return l[idx + 1].state
end
"####;
